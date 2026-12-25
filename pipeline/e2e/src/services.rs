//! The services under test, as real processes that can be killed.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use hm_e2e::Res;
use tokio::process::{Child, Command};

/// Which service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Indexer,
    Timescale,
    Redis,
}

/// All services, in start order.
pub const ALL: [Service; 3] = [Service::Indexer, Service::Timescale, Service::Redis];

/// Command lines and running processes.
pub struct Services {
    pub binaries: PathBuf,
    pub logs: PathBuf,
    /// Options shared by all: brokers, prefix and registry.
    pub common: Vec<String>,
    pub indexer: Vec<String>,
    pub chain: String,
    pub database_url: String,
    pub redis_url: String,
    pub running: [Option<Child>; 3],
    pub kills: u64,
}

impl Services {
    fn command(&self, service: Service) -> Res<Command> {
        let (binary, name) = match service {
            Service::Indexer => ("hm-indexer", "indexer"),
            Service::Timescale => ("hm-sink", "timescale"),
            Service::Redis => ("hm-sink", "redis"),
        };
        let log = log_file(&self.logs, name)?;
        let mut command = Command::new(self.binaries.join(binary));
        command.args(&self.common);
        if service != Service::Indexer {
            command.args(["--chains", &self.chain, name]);
        }
        // URLs hold passwords, so they don't go on the command line.
        command
            .env("DATABASE_URL", &self.database_url)
            .env("REDIS_URL", &self.redis_url)
            .stdout(Stdio::null())
            .stderr(log)
            .kill_on_drop(true);
        Ok(command)
    }

    /// Starts a service, with extra options for the indexer.
    pub fn start_with(&mut self, service: Service, options: &[&str]) -> Res<()> {
        let mut command = self.command(service)?;
        if service == Service::Indexer {
            command.args(options).args(&self.indexer);
        }
        self.running[service as usize] = Some(command.spawn()?);
        Ok(())
    }

    /// Starts a service.
    pub fn start(&mut self, service: Service) -> Res<()> {
        self.start_with(service, &[])
    }

    /// `SIGKILL`, as in a crash.
    pub async fn kill(&mut self, service: Service) -> Res<()> {
        if let Some(mut child) = self.running[service as usize].take() {
            if let Some(status) = child.try_wait()? {
                return Err(format!("{service:?} had stopped by itself: {status}").into());
            }
            child.kill().await?;
            self.kills += 1;
        }
        Ok(())
    }

    /// Kills a service and starts it again.
    pub async fn crash(&mut self, service: Service) -> Res<()> {
        self.kill(service).await?;
        self.start(service)
    }

    /// Starts a second indexer next to the running one and returns the first.
    pub fn second_indexer(&mut self) -> Res<Child> {
        let first = self.running[Service::Indexer as usize].take();
        self.start(Service::Indexer)?;
        first.ok_or_else(|| "no indexer".into())
    }
}

fn log_file(directory: &Path, name: &str) -> Res<std::fs::File> {
    let path = directory.join(format!("{name}.log"));
    Ok(OpenOptions::new().create(true).append(true).open(path)?)
}
