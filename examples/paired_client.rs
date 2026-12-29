//! Local protocol exercise with a loopback issuer. This build never reads the OS keyring.
use crimson_manager::{
    connection::{Api, Client},
    mcp::Server,
    runtime::Runtime,
};
use std::thread;

fn main() -> Result<(), String> {
    let port = std::env::args()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("missing_test_port")?;
    let selection = std::env::args_os().nth(2);
    let auto = selection.as_deref().is_some_and(|s| s == "--onboard");
    let client = if auto { Client::Manager } else { Client::Mcp };
    let mut api = Api::fixture(port, client);
    let pair = api.pair(client.scopes())?;
    eprintln!("LOCAL_PAIR {}", pair.code);
    loop {
        thread::sleep(pair.interval);
        if api.poll(&pair)? {
            break;
        }
    }
    let root = std::env::temp_dir().join(format!("crimson-stdio-{:032x}", rand::random::<u128>()));
    std::fs::create_dir(&root).map_err(|_| "test_directory")?;
    let final_path = root.canonicalize().map_err(|_| "test_directory")?;
    let parent = std::env::temp_dir()
        .canonicalize()
        .map_err(|_| "test_directory")?;
    if final_path.parent() != Some(parent.as_path()) {
        return Err("test_directory".into());
    }
    let result = (|| -> Result<(), String> {
        let mut runtime = Runtime::new(api, final_path.clone());
        if auto {
            if let Some(existing) = std::env::args_os().nth(3) {
                runtime.configure_python(std::path::Path::new(&existing))?;
            }
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let status = runtime.onboard(&Default::default(), None, &cancel, |stage| {
                eprintln!("SETUP {stage}");
            })?;
            if status["browser"]["installed"] != true {
                return Err("first_run_incomplete".into());
            }
        } else if let Some(interpreter) = selection {
            runtime.configure_python(std::path::Path::new(&interpreter))?;
        }
        Server::new(runtime)
            .serve_stdio()
            .map_err(|_| "test_io".into())
    })();
    std::fs::remove_dir_all(final_path).map_err(|_| "test_cleanup")?;
    result
}
