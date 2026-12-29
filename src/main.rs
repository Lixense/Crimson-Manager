use crimson_manager::{
    VERSION,
    connection::{Api, Client, PAIR_URL, data_dir},
    mcp::Server,
    runtime::Runtime,
};
use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "Crimson Manager
  pair <manager|mcp>     Connect a local app through Access & apps
  setup <absolute-path>  Install the pinned SDK in a private virtual environment
  python <absolute-path> Select the signed-in Python SDK environment
  forget <manager|mcp>   Remove the credential on this computer
  release                Show the public browser release
  web                    Open a private 15-minute local profile dashboard
  mcp                    Start the local MCP server on standard input/output
  --version              Show the installed manager version";
fn client(s: &str) -> Result<Client, String> {
    match s {
        "mcp" => Ok(Client::Mcp),
        "manager" => Ok(Client::Manager),
        _ => Err("expected_manager_or_mcp".into()),
    }
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {
        eprintln!("Crimson Manager could not complete the request.")
    }));
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("Crimson Manager: {code}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["help"] | ["--help"] => println!("{HELP}"),
        ["--version"] => println!("{VERSION}"),
        ["release"] => println!("{}", Api::new(Client::Manager).latest()?),
        ["web"] => {
            if !io::stderr().is_terminal() {
                return Err("open_a_trusted_terminal".into());
            }
            let view = crimson_manager::web::WebView::open()?;
            eprintln!(
                "Local web view open for up to 15 minutes. Keep this terminal open. Press Ctrl+C to end."
            );
            view.wait();
        }
        ["mcp"] => {
            let rt = Runtime::new(Api::new(Client::Mcp), data_dir()?);
            Server::new(rt).serve_stdio().map_err(|_| "stdio_closed")?;
        }
        ["pair", name] => {
            if !io::stderr().is_terminal() {
                return Err("open_a_trusted_terminal".into());
            }
            let client = client(name)?;
            let mut api = Api::new(client);
            let pair = api.pair(client.scopes())?;
            eprintln!(
                "Sign in at {PAIR_URL}\nEnter {} within five minutes. Review each permission. Never share this code.",
                pair.code
            );
            loop {
                std::thread::sleep(pair.interval);
                if api.poll(&pair)? {
                    break;
                }
            }
            eprintln!("Connected. You can revoke access at any time in the dashboard.");
        }
        ["setup", path] => {
            if !io::stderr().is_terminal() {
                return Err("open_a_trusted_terminal".into());
            }
            let mut rt = Runtime::new(Api::new(Client::Manager), data_dir()?);
            rt.setup_python(Path::new(path), &std::sync::atomic::AtomicBool::new(false))?;
            eprintln!(
                "SDK selected. Use Browser & SDK in Crimson Manager to check the signed browser."
            );
        }
        ["python", path] => {
            if !io::stderr().is_terminal() {
                return Err("open_a_trusted_terminal".into());
            }
            let mut rt = Runtime::new(Api::new(Client::Manager), data_dir()?);
            rt.configure_python(Path::new(path))?;
            eprintln!("Python SDK verified and selected.");
        }
        ["forget", name] => {
            client(name)?.forget()?;
            eprintln!(
                "Local credential removed. Revoke this app in Access & apps to end server access."
            );
        }
        _ => return Err("see --help for available commands".into()),
    }
    Ok(())
}
