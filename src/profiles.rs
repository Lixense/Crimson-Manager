//! Account-local profile metadata. Only the SDK opens browser data and owns its lock.

use crate::connection::hex;
use rand::{Rng, RngCore, rngs::OsRng};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const AVATARS: [&str; 12] = [
    "hood", "cat", "ghost", "owl", "robot", "rabbit", "fox", "frog", "penguin", "wolf", "skull",
    "octopus",
];

pub fn random_avatar() -> &'static str {
    AVATARS[rand::thread_rng().gen_range(0..AVATARS.len())]
}

#[derive(Serialize, Clone, Debug)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub locale: String,
    pub headless: bool,
    pub updated_at: i64,
}

pub struct Store {
    db: Connection,
    root: PathBuf,
}

fn storage_error(error: rusqlite::Error) -> String {
    match error {
        rusqlite::Error::QueryReturnedNoRows => "profile_not_found",
        _ => "profile_storage_error",
    }
    .into()
}

pub(crate) fn private_dir(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(path)
        .map_err(|_| "private_storage_unavailable")?;
    let meta = path
        .symlink_metadata()
        .map_err(|_| "private_storage_unavailable")?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("private_storage_unavailable".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // A directory junction is also a redirection on Windows.
        if meta.file_attributes() & 0x400 != 0 {
            return Err("private_storage_unavailable".into());
        }
    }
    Ok(())
}

fn new_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| "randomness_unavailable")?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let s = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..]
    ))
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
        })
    {
        Ok(())
    } else {
        Err("invalid_profile_id".into())
    }
}

fn valid_locale(locale: &str) -> bool {
    if locale.is_empty() {
        return true;
    }
    if !locale.is_ascii() || locale.len() > 12 {
        return false;
    }
    let mut parts = locale.split('-');
    let letters = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let lang = parts.next().unwrap_or("");
    if !matches!(lang.len(), 2 | 3) || !letters(lang) {
        return false;
    }
    let mut region = parts.next();
    if region.is_some_and(|s| s.len() == 4 && letters(s)) {
        region = parts.next();
    }
    parts.next().is_none()
        && region.is_none_or(|s| {
            (s.len() == 2 && letters(s)) || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
        })
}

fn normalized(text: &str) -> Result<String, String> {
    if text.chars().count() > 100 || text.chars().any(char::is_control) {
        return Err("invalid_profile_name".into());
    }
    Ok(text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase())
}

fn read_profile(row: &Row<'_>) -> rusqlite::Result<Profile> {
    Ok(Profile {
        id: row.get(0)?,
        name: row.get(1)?,
        avatar: row.get(2)?,
        locale: row.get(3)?,
        headless: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

pub(crate) fn interpreter(path: &Path) -> Result<&str, String> {
    // Keep a venv's interpreter symlink intact so Python sees its pyvenv.cfg.
    let value = path.to_str().ok_or("invalid_python_path")?;
    if !path.is_absolute() || !path.is_file() || value.chars().any(char::is_control) {
        return Err("invalid_python_path".into());
    }
    #[cfg(windows)]
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return Err("invalid_python_path".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = path
            .metadata()
            .map_err(|_| "invalid_python_path")?
            .permissions();
        if permissions.mode() & 0o111 == 0 {
            return Err("invalid_python_path".into());
        }
    }
    Ok(value)
}

impl Store {
    pub fn open(dir: &Path, namespace: &str) -> Result<Self, String> {
        if !hex(namespace, 64) {
            return Err("invalid_namespace".into());
        }
        if !dir.is_absolute() || dir.components().any(|c| c == Component::ParentDir) {
            return Err("private_storage_unavailable".into());
        }
        private_dir(dir)?;
        let root = dir.join(namespace);
        private_dir(&root)?;
        let db = Connection::open_with_flags(
            root.join("profiles.sqlite3"),
            OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(storage_error)?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(storage_error)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
             PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS profiles(
                id TEXT PRIMARY KEY, name TEXT NOT NULL, avatar TEXT NOT NULL,
                locale TEXT NOT NULL, headless INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                search TEXT NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS recent ON profiles(updated_at DESC, id);
             CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;"
        ).map_err(storage_error)?;
        Ok(Self { db, root })
    }

    pub fn root(&self) -> PathBuf {
        self.root.clone()
    }

    pub fn sdk_python(&self) -> Result<Option<PathBuf>, String> {
        let value: Option<String> = self
            .db
            .query_row("SELECT value FROM settings WHERE key='python'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(storage_error)?;
        value
            .map(|s| interpreter(Path::new(&s)).map(PathBuf::from))
            .transpose()
    }

    pub fn set_sdk_python(&self, path: &Path) -> Result<(), String> {
        self.db.execute(
            "INSERT INTO settings VALUES('python', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [interpreter(path)?],
        ).map_err(storage_error)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Profile, String> {
        validate_id(id)?;
        self.db
            .query_row(
                "SELECT id,name,avatar,locale,headless,updated_at FROM profiles WHERE id=?1",
                [id],
                read_profile,
            )
            .map_err(storage_error)
    }

    pub fn list(&self, search: &str, offset: u32, limit: u32) -> Result<Vec<Profile>, String> {
        let mut query = self
            .db
            .prepare_cached(
                "SELECT id,name,avatar,locale,headless,updated_at FROM profiles
             WHERE ?1='' OR instr(search, ?1)>0
             ORDER BY updated_at DESC,id LIMIT ?2 OFFSET ?3",
            )
            .map_err(storage_error)?;
        query
            .query_map(
                params![normalized(search)?, limit.min(100), offset],
                read_profile,
            )
            .map_err(storage_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage_error)
    }

    pub fn count(&self, search: &str) -> Result<u32, String> {
        let search = normalized(search)?;
        if search.is_empty() {
            return self
                .db
                .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
                .map_err(storage_error);
        }
        self.db
            .query_row(
                "SELECT COUNT(*) FROM profiles WHERE instr(search, ?1)>0",
                [search],
                |r| r.get(0),
            )
            .map_err(storage_error)
    }

    pub fn create(
        &self,
        name: &str,
        avatar: &str,
        locale: &str,
        headless: bool,
    ) -> Result<Profile, String> {
        self.save(None, name, avatar, locale, headless)
    }

    pub fn update(
        &self,
        id: &str,
        name: &str,
        avatar: &str,
        locale: &str,
        headless: bool,
    ) -> Result<Profile, String> {
        validate_id(id)?;
        self.save(Some((id, None)), name, avatar, locale, headless)
    }

    // A web tab can remain open while the desktop saves a newer revision.
    pub(crate) fn update_revision(&self, p: &Profile) -> Result<Profile, String> {
        validate_id(&p.id)?;
        self.save(
            Some((&p.id, Some(p.updated_at))),
            &p.name,
            &p.avatar,
            &p.locale,
            p.headless,
        )
        .map_err(|e| {
            if e == "profile_not_found" {
                "profile_changed".into()
            } else {
                e
            }
        })
    }

    fn save(
        &self,
        id: Option<(&str, Option<i64>)>,
        name: &str,
        avatar: &str,
        locale: &str,
        headless: bool,
    ) -> Result<Profile, String> {
        let search = normalized(name)?;
        if search.is_empty() {
            return Err("invalid_profile_name".into());
        }
        if !AVATARS.contains(&avatar) {
            return Err("invalid_avatar".into());
        }
        if !valid_locale(locale) {
            return Err("invalid_locale".into());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock_error")?
            .as_millis() as i64;
        let (key,sql) = match id {
            Some((existing, _)) => (existing.to_owned(),
                "UPDATE profiles SET name=?2, avatar=?3, locale=?4, headless=?5, updated_at=max(updated_at+1,?6), search=?7 WHERE id=?1
                 AND (?8 IS NULL OR updated_at=?8)
                 RETURNING id,name,avatar,locale,headless,updated_at"),
            None => (new_id()?,
                "INSERT INTO profiles(id,name,avatar,locale,headless,updated_at,search) VALUES(?1,?2,?3,?4,?5,?6,?7)
                 RETURNING id,name,avatar,locale,headless,updated_at"),
        };
        let mut query = self.db.prepare_cached(sql).map_err(storage_error)?;
        let version = id.and_then(|(_, revision)| revision);
        let fields = params![
            key,
            name.trim(),
            avatar,
            locale,
            headless,
            now,
            search,
            version
        ];
        let count = query.parameter_count();
        query
            .query_row(&fields[..count], read_profile)
            .map_err(storage_error)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Instant;

    pub(crate) struct Workspace(pub(crate) PathBuf);

    impl Workspace {
        pub(crate) fn new() -> Self {
            // SQLite NOFOLLOW rejects macOS's /var alias even above the new directory.
            let parent = std::env::temp_dir().canonicalize().unwrap();
            let path = parent.join(format!("crimson-profile-test-{}", new_id().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn open(&self) -> Store {
            Store::open(&self.0, &"a".repeat(64)).unwrap()
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let path = self.0.canonicalize().unwrap();
            assert_eq!(
                path.parent().unwrap(),
                std::env::temp_dir().canonicalize().unwrap()
            );
            assert_eq!(path.file_name(), self.0.file_name());
            assert!(self.0.symlink_metadata().unwrap().is_dir());
            fs::remove_dir_all(path).unwrap();
            assert!(!self.0.exists());
        }
    }

    #[test]
    fn persists_across_reopen_and_isolates_accounts() {
        let temp = Workspace::new();
        assert_eq!(temp.0, temp.0.canonicalize().unwrap());
        let exe = std::env::current_exe().unwrap();
        let saved = {
            let store = temp.open();
            assert!(store.root().is_absolute());
            assert_eq!(store.root(), temp.0.join("a".repeat(64)));
            assert!(store.sdk_python().unwrap().is_none());
            assert!(store.set_sdk_python(Path::new("python")).is_err());
            store.set_sdk_python(&exe).unwrap();
            let first = store
                .create("   Café   主   ", "owl", "en-US", true)
                .unwrap();
            assert_eq!(first.name, "Café   主");
            assert_eq!(store.count(" CAFÉ 主 ").unwrap(), 1);
            let updated = store
                .update(&first.id, "Work %_", "rabbit", "zh-Hant-TW", false)
                .unwrap();
            assert!(updated.updated_at > first.updated_at);
            assert_eq!(store.count("café").unwrap(), 0);
            updated
        };
        let store = temp.open();
        assert_eq!(store.sdk_python().unwrap(), Some(exe));
        let restored = store.get(&saved.id).unwrap();
        assert_eq!(restored.avatar, "rabbit");
        assert_eq!(restored.locale, "zh-Hant-TW");
        assert!(!restored.headless);
        let second = Store::open(&temp.0, &"b".repeat(64)).unwrap();
        assert_ne!(store.root(), second.root());
        assert_eq!(second.count("").unwrap(), 0);
        assert!(second.sdk_python().unwrap().is_none());
        assert_eq!(second.get(&saved.id).unwrap_err(), "profile_not_found");
        assert!(second.update(&saved.id, "No", "cat", "", true).is_err());
        assert_eq!(second.count("").unwrap(), 0);
        let peer = temp.open();
        peer.create("Work ABC", "cat", "es-419", true).unwrap();
        assert_eq!(store.count("%_").unwrap(), 1);
        assert_eq!(store.list("%_", 0, 10).unwrap()[0].id, saved.id);
        assert_eq!(store.count("wORk").unwrap(), 2);
    }

    #[test]
    fn rejects_invalid_metadata_before_writes() {
        let temp = Workspace::new();
        for invalid in [
            "../other".into(),
            "A".repeat(64),
            "a".repeat(63),
            "0".repeat(65),
        ] {
            assert!(Store::open(&temp.0, &invalid).is_err());
        }
        let store = temp.open();
        for invalid in ["", "  ", "n\n", "\t", "ab\0c", &"a".repeat(101)] {
            assert!(store.create(invalid, "cat", "", true).is_err());
        }
        for invalid in [
            "en-",
            "-US",
            "en-unknown",
            "123",
            "en-u-US",
            "--flag",
            "en\n",
        ] {
            assert_eq!(
                store.create("A", "cat", invalid, true).unwrap_err(),
                "invalid_locale"
            );
        }
        assert_eq!(
            store.create("A", "cat.svg", "", true).unwrap_err(),
            "invalid_avatar"
        );
        for invalid in [
            "../other",
            "",
            "a",
            &"a".repeat(36),
            "9f42b35c-eca5-488a-9092-cabcb9d7398g",
        ] {
            assert_eq!(store.get(invalid).unwrap_err(), "invalid_profile_id");
        }
        assert_eq!(store.count("").unwrap(), 0);
    }

    #[test]
    fn indexes_ten_thousand_profiles_without_creating_browser_directories() {
        let temp = Workspace::new();
        let store = temp.open();
        let start = Instant::now();
        for n in 0..10_000 {
            store
                .create(
                    &format!("Profile {n:05}"),
                    AVATARS[n % AVATARS.len()],
                    "",
                    true,
                )
                .unwrap();
        }
        let created = start.elapsed();
        let query = Instant::now();
        assert_eq!(store.count("").unwrap(), 10_000);
        let first = store.list("", 0, 500).unwrap();
        assert_eq!(first.len(), 100);
        let page = store.list("", 50, 50).unwrap();
        assert!(first[50..].iter().zip(&page).all(|(a, b)| a.id == b.id));
        assert_eq!(page.len(), 50);
        assert_eq!(store.list("", 9_999, 100).unwrap().len(), 1);
        assert!(store.list("", 10_000, 100).unwrap().is_empty());
        let pages = query.elapsed();
        let search = Instant::now();
        assert_eq!(store.count("profile 098").unwrap(), 100);
        assert_eq!(store.list("PROFILE 098", 0, 100).unwrap().len(), 100);
        let filter = search.elapsed();
        assert!(
            fs::read_dir(store.root()).unwrap().all(|entry| entry
                .unwrap()
                .file_type()
                .unwrap()
                .is_file())
        );
        println!(
            "10000 individual commits {created:?}, count and four pages {pages:?}, literal count and page {filter:?}"
        );
    }
}
