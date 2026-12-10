mod rfb;
mod viewer;

use std::io::{self, IsTerminal, Read, Write};
use std::process::Child;
use std::thread;

use anyhow::{Context, Result, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use clap::ValueEnum;
use dialoguer::Select;

use crate::config::Config;
use crate::project::Registry;
use crate::{attach, chat, console, fingerprint, output, quote, remote, ssh};

const DOCKERFILE: &str = include_str!("Dockerfile");
const PREPARE: &str = include_str!("prepare.sh");
const REMOVE: &str = include_str!("remove.sh");
const START: &str = include_str!("start.sh");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Browser {
    #[default]
    Firefox,
    Webkit,
}

impl Browser {
    pub fn label(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox ESR",
            Self::Webkit => "GNOME Web",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Firefox => "firefox",
            Self::Webkit => "webkit",
        }
    }

    fn packages(self) -> &'static str {
        match self {
            Self::Firefox => "firefox-esr",
            Self::Webkit => "epiphany-browser dbus-daemon dbus-session-bus-common",
        }
    }
}

pub fn run(name: Option<&str>, browser: Browser) -> Result<()> {
    console::ensure_supported()?;
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "the VPS browser needs an interactive terminal"
    );
    let graphics = viewer::Graphics::detect()?;
    let size = viewer::Viewport::read()?.browser_size();
    let (network, project) = if let Some(name) = name {
        let mut registry = Registry::open()?;
        let name = registry.get(name)?.name.clone();
        let attached = attach::ensure(&mut registry, &name, None)?;
        let id = attached.project.id();
        (format!("container:{id}"), Some((id, attached.agent)))
    } else {
        ssh::install_host_alias(&Config::load()?)?;
        ("sai-net".to_owned(), None)
    };
    let engine = browser.name();
    let label = browser.label();
    let fingerprint = fingerprint::of(&format!("{DOCKERFILE}\n{}", browser.packages()));
    let image = format!("sai-browser:{engine}-{fingerprint}");
    remote::run(
        PREPARE,
        &[
            &image,
            &BASE64_STANDARD.encode(DOCKERFILE),
            browser.packages(),
            label,
            engine,
        ],
    )?;
    let url = project
        .and_then(|(id, agent)| chat::login::url(&id, agent))
        .unwrap_or_default();
    let network = quote::shell(&network);
    let command = format!(
        "exec docker run --pull=never --rm -i --init --log-driver=none --shm-size=256m --cap-drop=ALL \
         --security-opt=no-new-privileges --network {network} {image} bash -c {} browser {} {} {engine}",
        quote::shell(START),
        size.width,
        size.height,
    );
    let mut ssh = BrowserProcess(remote::stream(&command)?);
    let mut writer = ssh.0.stdin.take().context("missing browser input stream")?;
    let reader = ssh
        .0
        .stdout
        .take()
        .context("missing browser output stream")?;
    let mut stderr = ssh
        .0
        .stderr
        .take()
        .context("missing browser error stream")?;
    let diagnostics = thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).ok();
        output::printable(String::from_utf8_lossy(&bytes).trim())
    });
    let result = writeln!(writer, "{url}")
        .with_context(|| format!("could not send the URL to {label} on the VPS"))
        .and_then(|()| viewer::run(graphics, label, io::BufReader::new(reader), writer));
    drop(ssh);
    match (result, diagnostics.join()) {
        (Err(error), Ok(details)) if !details.is_empty() => Err(error.context(details)),
        (result, _) => result,
    }
}

pub fn choose_removal(browser: Option<Browser>) -> Result<()> {
    if let Some(browser) = browser {
        return remove(browser);
    }
    let browsers = Browser::value_variants();
    let labels: Vec<_> = browsers.iter().map(|browser| browser.label()).collect();
    if let Some(index) = Select::new()
        .with_prompt("Remove a browser from the VPS")
        .items(&labels)
        .default(0)
        .interact_opt()?
    {
        remove(browsers[index])?;
    }
    Ok(())
}

pub fn remove(browser: Browser) -> Result<()> {
    ssh::install_host_alias(&Config::load()?)?;
    remote::run(REMOVE, &[browser.name(), browser.label()])
}

struct BrowserProcess(Child);

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        for _ in 0..40 {
            if self.0.try_wait().is_ok_and(|status| status.is_some()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        self.0.kill().ok();
        self.0.wait().ok();
    }
}
