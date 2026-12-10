use super::FlasherWindow;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, fs, path::PathBuf, rc::Rc};

#[derive(Default)]
struct Browser {
    current: Option<PathBuf>,
    choices: Vec<PathBuf>,
}

impl Browser {
    fn show(&mut self, ui: &FlasherWindow, path: Option<PathBuf>) {
        let mut choices = Vec::new();
        if let Some(directory) = &path {
            let entries = match fs::read_dir(directory) {
                Ok(entries) => entries,
                Err(error) => {
                    ui.set_folder_error(error.to_string().into());
                    return;
                }
            };
            choices.extend(entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()));
            choices.sort();
        } else if cfg!(windows) {
            choices.extend((b'A'..=b'Z').map(|letter| PathBuf::from(format!("{}:\\", char::from(letter))))
                .filter(|path| path.is_dir()));
        } else {
            choices.push(PathBuf::from("/"));
        }
        let labels: Vec<SharedString> = choices.iter().map(|path| {
            path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().as_ref().into()
        }).collect();
        ui.set_folder_choices(ModelRc::new(VecModel::from(labels)));
        ui.set_folder_path(path.as_ref().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default().into());
        ui.set_folder_error(SharedString::default());
        self.current = path;
        self.choices = choices;
    }
}

pub fn connect(ui: &FlasherWindow) {
    let browser = Rc::new(RefCell::new(Browser::default()));
    let weak = ui.as_weak();
    let state = browser.clone();
    ui.on_browse(move || {
        if let Some(ui) = weak.upgrade() {
            let typed = PathBuf::from(ui.get_kit().trim());
            let start = if typed.is_dir() { Some(typed) } else { std::env::current_dir().ok() };
            let mut browser = state.borrow_mut();
            browser.show(&ui, None);
            if start.is_some() {
                browser.show(&ui, start);
            }
            ui.set_browsing(true);
        }
    });
    let weak = ui.as_weak();
    let state = browser.clone();
    ui.on_open_folder(move |index| {
        if let Some(ui) = weak.upgrade() {
            let mut browser = state.borrow_mut();
            if let Some(path) = browser.choices.get(index as usize).cloned() {
                browser.show(&ui, Some(path));
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_parent_folder(move || {
        if let Some(ui) = weak.upgrade() {
            let mut browser = browser.borrow_mut();
            let parent = browser.current.as_ref().and_then(|path| path.parent()).map(PathBuf::from);
            browser.show(&ui, parent);
        }
    });
}
