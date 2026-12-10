use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use anyhow::Result;
use ratatui::DefaultTerminal;

use crate::agent::{Agent, Start};
use crate::project::folders::{self, Plan};
use crate::project::{Registry, change, history, remove, rename, stop};
use crate::{
    browser, chat, doctor, logs, output, reset, services, shell, snapshot, update, upgrade,
};

pub enum Action {
    Open(Session),
    Run(Task),
    /// Into the sai the menu just installed
    Restart,
}

pub enum Session {
    Chat(String, Start),
    Shell(String),
    Browser(browser::Browser),
    History(String),
    Services(String),
    Vps,
}

pub enum Task {
    Folders {
        project: String,
        agent: Option<Agent>,
        plan: Plan,
        git: bool,
    },
    RemoveChat {
        project: String,
        agent: Agent,
        chat: String,
    },
    Change(String, Agent),
    Rename {
        project: String,
        name: String,
    },
    Restore {
        project: String,
        snapshot: String,
        target: Option<String>,
    },
    Stop(String),
    RemoveBrowser(browser::Browser),
    Remove {
        name: String,
        purge: bool,
    },
    Update,
    Upgrade,
    Doctor,
    Logs,
    Reset,
}

pub enum Progress {
    Line(String),
    Done(Result<(), String>),
}

impl Task {
    pub fn title(&self) -> String {
        match self {
            Task::Folders { project, .. } => format!("folders {project}"),
            Task::Change(project, agent) => format!("change {agent} {project}"),
            Task::RemoveChat { project, .. } => format!("rm chat in {project}"),
            Task::Rename { project, name } => format!("rename {project} {name}"),
            Task::Restore { snapshot, .. } => format!("restore {snapshot}"),
            Task::Stop(name) => format!("stop {name}"),
            Task::RemoveBrowser(engine) => format!("remove {}", engine.label()),
            Task::Remove { name, purge: false } => format!("rm {name}"),
            Task::Remove { name, purge: true } => format!("rm {name} --purge"),
            Task::Update => "update".to_owned(),
            Task::Upgrade => "upgrade".to_owned(),
            Task::Doctor => "doctor".to_owned(),
            Task::Logs => "logs".to_owned(),
            Task::Reset => "reset".to_owned(),
        }
    }
}

pub fn open(terminal: &mut DefaultTerminal, session: Session) -> Result<()> {
    super::restore();
    let result = match session {
        Session::Chat(project, start) => chat::run(Some(&project), None, start),
        Session::Shell(project) => shell::run(Some(&project)),
        Session::Browser(engine) => browser::run(None, engine),
        Session::History(project) => history::run(Some(&project)).and_then(|()| wait_for_enter()),
        Session::Services(project) => services::menu::run(Some(&project)),
        Session::Vps => shell::vps(),
    };
    if let Err(error) = &result {
        logs::error(error);
        eprintln!("Error: {error:#}");
        wait_for_enter()?;
    }
    *terminal = super::init()?;
    Ok(())
}

pub fn spawn(task: Task) -> Receiver<Progress> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let lines = sender.clone();
        output::capture(move |line| {
            lines.send(Progress::Line(line)).ok();
        });
        let result = execute(task).map_err(|error| {
            logs::error(&error);
            format!("{error:#}")
        });
        sender.send(Progress::Done(result)).ok();
    });
    receiver
}

fn execute(task: Task) -> Result<()> {
    match task {
        Task::Folders {
            project,
            agent,
            plan,
            git,
        } => folders::apply(&project, agent, plan, git),
        Task::Change(project, agent) => change::run(Some(&project), agent),
        Task::RemoveChat {
            project,
            agent,
            chat,
        } => chat::chats::remove(&project, agent, &chat),
        Task::Rename { project, name } => rename::run(&project, &name),
        Task::Restore {
            project,
            snapshot,
            target,
        } => {
            let registry = Registry::open()?;
            snapshot::restore(registry.get(&project)?, &snapshot, target.as_deref())
        }
        Task::Stop(name) => stop::run(Some(&name)),
        Task::RemoveBrowser(engine) => browser::remove(engine),
        Task::Remove { name, purge } => remove::run(&name, purge),
        Task::Update => update::run(),
        Task::Upgrade => upgrade::run(true),
        Task::Doctor => doctor::run(),
        Task::Logs => logs::report(),
        Task::Reset => reset::execute(false),
    }
}

fn wait_for_enter() -> Result<()> {
    print!("\nPress Enter to return to sai");
    io::stdout().flush()?;
    io::stdin().read_line(&mut String::new())?;
    Ok(())
}
