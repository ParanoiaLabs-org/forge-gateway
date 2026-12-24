use std::io::Read;
use std::process::ExitCode;

use forge_gateway::app::App;
use forge_gateway::cli::{self, Command};
use forge_gateway::{audit, config, http, util};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match cli::parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("forge-gateway: {e}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    match command {
        Command::Version => println!("forge-gateway {}", forge_gateway::VERSION),
        Command::GenSecret => {
            let (secret, hash) = cli::gen_secret();
            println!("secret: {secret}\nsecret_hash: {hash}");
        }
        Command::HashSecret => {
            let mut input = String::new();
            if std::io::stdin().read_to_string(&mut input).is_err() || input.trim().len() < 32 {
                eprintln!("forge-gateway: expected a secret of at least 32 characters on stdin");
                return ExitCode::FAILURE;
            }
            println!("{}", util::sha256_hex(input.trim().as_bytes()));
        }
        Command::Check { config } => match config::load(&config) {
            Ok(settings) => println!(
                "ok: {} agent(s), listening on {}, Forgejo at {}",
                settings.agents.len(),
                settings.listen,
                settings.forgejo_url
            ),
            Err(e) => {
                eprintln!("forge-gateway: {e}");
                return ExitCode::FAILURE;
            }
        },
        Command::Serve { config } => {
            let settings = match config::load(&config) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("forge-gateway: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(e) = serve(settings) {
                eprintln!("forge-gateway: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

#[tokio::main]
async fn serve(settings: config::Settings) -> Result<(), String> {
    let listen = settings.listen.clone();
    let app = App::new(settings)?;
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| format!("binding {listen}: {e}"))?;
    audit::log("started", serde_json::json!({ "listen": listen, "version": forge_gateway::VERSION }));
    http::server::spawn_housekeeping(app.clone());
    tokio::select! {
        result = http::server::serve(app, listener) => result.map_err(|e| e.to_string()),
        _ = shutdown() => {
            audit::log("stopping", serde_json::json!({}));
            Ok(())
        }
    }
}

async fn shutdown() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
