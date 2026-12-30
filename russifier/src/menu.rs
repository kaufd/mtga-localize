//! What the menu shows and does on every system; the system modules only draw it.
use crate::Result;
use crate::install::{self, Env, Status};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

pub const RESTORE_TITLE: &str = "Вернуть оригинал?";
pub const RESTORE_TEXT: &str =
    "Карты и подсказки снова станут английскими. Чужие изменения в этих файлах тоже пропадут.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Install,
    /// Ask with `RESTORE_TITLE` and `RESTORE_TEXT` first.
    Restore,
    Quit,
}

pub enum Row {
    Text(String),
    Separator,
    Button {
        title: &'static str,
        action: Action,
        enabled: bool,
    },
}

enum Message {
    Status(Result<Status>),
    Done(Result<String>),
}

pub struct Menu {
    env: fn() -> Result<Env>,
    arena_running: fn() -> Result<bool>,
    package: PathBuf,
    running: Result<bool>,
    /// `None` while the files are being checked.
    status: Option<Result<Status>>,
    /// Title of the operation in progress.
    busy: Option<&'static str>,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
}

impl Menu {
    pub fn new(
        package: PathBuf,
        env: fn() -> Result<Env>,
        arena_running: fn() -> Result<bool>,
    ) -> Self {
        let (sender, receiver) = channel();
        let menu = Self {
            env,
            arena_running,
            package,
            running: arena_running(),
            status: None,
            busy: None,
            sender,
            receiver,
        };
        menu.refresh();
        menu
    }

    pub fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Hashing the databases takes a while, so it never runs on the main thread.
    fn refresh(&self) {
        let (env, sender, package) = (self.env, self.sender.clone(), self.package.clone());
        thread::spawn(move || {
            let status = env().and_then(|env| install::status(&env, &package));
            let _ = sender.send(Message::Status(status));
        });
    }

    pub fn install(&mut self) {
        let (env, package) = (self.env, self.package.clone());
        self.start(
            "Перевод устанавливается…",
            move || install::install(&env()?, &package),
        );
    }

    pub fn restore(&mut self) {
        let env = self.env;
        self.start("Оригинал возвращается…", move || {
            install::restore(&env()?)
        });
    }

    fn start(
        &mut self,
        title: &'static str,
        work: impl FnOnce() -> Result<String> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        self.busy = Some(title);
        let sender = self.sender.clone();
        thread::spawn(move || {
            let _ = sender.send(Message::Done(work()));
        });
    }

    /// Call every second. Returns whether the rows changed and the finished operations.
    pub fn update(&mut self) -> (bool, Vec<Result<String>>) {
        let running = (self.arena_running)();
        let mut changed = self.running != running;
        // Arena may have updated its files while it was open.
        if changed && running == Ok(false) {
            self.refresh();
        }
        self.running = running;
        let mut finished = Vec::new();
        while let Ok(message) = self.receiver.try_recv() {
            changed = true;
            match message {
                Message::Status(status) => self.status = Some(status),
                Message::Done(result) => {
                    self.busy = None;
                    self.status = None;
                    self.refresh();
                    finished.push(result);
                }
            }
        }
        (changed, finished)
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Text(match &self.running {
            Ok(true) => "Закройте MTG Arena".into(),
            Ok(false) => "MTG Arena закрыта".into(),
            Err(error) => error.clone(),
        })];
        match (self.busy, &self.status) {
            (Some(title), _) => rows.push(Row::Text(title.into())),
            (None, None) => rows.push(Row::Text("Файлы проверяются…".into())),
            (None, Some(Ok(status))) => rows.extend(status.lines().into_iter().map(Row::Text)),
            (None, Some(Err(error))) => rows.push(Row::Text(error.clone())),
        }
        let ready = match &self.status {
            Some(Ok(status)) if self.running == Ok(false) && !self.busy() => Some(status),
            _ => None,
        };
        let button = |title, action, enabled| Row::Button {
            title,
            action,
            enabled,
        };
        rows.extend([
            Row::Separator,
            button(
                "Установить перевод",
                Action::Install,
                ready.is_some_and(Status::can_install),
            ),
            button(
                "Вернуть оригинал…",
                Action::Restore,
                ready.is_some_and(Status::can_restore),
            ),
            Row::Separator,
            button("Выйти", Action::Quit, !self.busy()),
        ]);
        rows
    }
}

/// Title and text of the message about a finished operation.
pub fn notice(result: Result<String>) -> (&'static str, String) {
    match result {
        Ok(text) => ("Готово", text),
        Err(text) => ("Не получилось", text),
    }
}
