use resvg::{tiny_skia, usvg};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn raster(path: &Path, side: u32) -> tiny_skia::Pixmap {
    let tree = usvg::Tree::from_data(
        &fs::read(path).unwrap(),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .unwrap();
    let mut pix = tiny_skia::Pixmap::new(side, side).unwrap();
    let scale = side as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pix.as_mut(),
    );
    pix
}

fn windows_icon(out: &Path, logo: &Path) {
    use std::process::Command;
    // A multi-resolution group keeps the brand legible in Explorer at every DPI.
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    let start = 6 + 16 * sizes.len();
    for size in sizes {
        let png = raster(logo, size).encode_png().unwrap();
        ico.extend_from_slice(&[size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&((start + images.len()) as u32).to_le_bytes());
        images.extend_from_slice(&png);
    }
    ico.extend(images);
    fs::write(out.join("camellia.ico"), ico).unwrap();
    fs::write(out.join("app.rc"), "1 ICON \"camellia.ico\"\n").unwrap();
    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let (program, args, resource) = if msvc {
        ("llvm-rc", &["/fo", "app.res", "app.rc"][..], "app.res")
    } else {
        (
            "windres",
            &["-i", "app.rc", "-O", "coff", "-o", "app.o"][..],
            "app.o",
        )
    };
    let cmd = Command::new(program).current_dir(out).args(args).status();
    let compiled = match cmd {
        Err(error) if msvc && error.kind() == std::io::ErrorKind::NotFound => {
            Command::new("rc.exe")
                .current_dir(out)
                .args(["/fo", "app.res", "app.rc"])
                .status()
        }
        result => result,
    };
    assert!(
        compiled
            .expect("Install a Windows resource compiler")
            .success(),
        "Unable to compile the application icon"
    );
    println!(
        "cargo:rustc-link-arg-bin=crimson-desktop={}",
        out.join(resource).display()
    );
}

fn render(path: &Path, out: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
    let pix = raster(path, 96);
    let stem = path.file_stem().unwrap().to_str().unwrap();
    fs::write(out.join(format!("{stem}.rgba")), pix.data()).unwrap();
}
fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mark = Path::new("../assets/camellia.svg");
    render(mark, &out);
    if env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        windows_icon(&out, mark);
    }
    println!("cargo:rerun-if-changed=../assets/avatars");
    let mut assets = String::from("pub const AVATAR_PIXELS: &[(&str,&[u8])] = &[\n");
    let mut files: Vec<_> = fs::read_dir("../assets/avatars")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "svg"))
        .collect();
    files.sort();
    for file in files {
        render(&file, &out);
        let id = file.file_stem().unwrap().to_str().unwrap();
        assert!(id.bytes().all(|b| b.is_ascii_lowercase()));
        assets.push_str(&format!(
            "(\"{id}\", include_bytes!(concat!(env!(\"OUT_DIR\"),\"/{id}.rgba\"))),\n"
        ));
    }
    assets.push_str("];\n");
    for (id, w, h) in [("arrival", 672, 448), ("empty", 480, 320)] {
        let path = format!("../assets/{id}.png");
        println!("cargo:rerun-if-changed={path}");
        let image = tiny_skia::Pixmap::decode_png(&fs::read(path).unwrap()).unwrap();
        assert_eq!(image.width() * h, image.height() * w);
        let mut reduced = tiny_skia::Pixmap::new(w, h).unwrap();
        let scale = w as f32 / image.width() as f32;
        reduced.draw_pixmap(
            0,
            0,
            image.as_ref(),
            &tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bicubic,
                ..Default::default()
            },
            tiny_skia::Transform::from_scale(scale, scale),
            None,
        );
        fs::write(out.join(format!("{id}.rgba")), reduced.data()).unwrap();
        let name = id.to_uppercase();
        assets.push_str(&format!(
            "pub const {name}_WIDTH: usize = {w};\npub const {name}_HEIGHT: usize = {h};\npub const {name}_PIXELS: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"),\"/{id}.rgba\"));\n"
        ));
    }
    fs::write(out.join("avatars.rs"), assets).unwrap();
}
