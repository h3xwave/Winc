//! Java main 的行号栏入口：只查找所属工作区根显式绑定到这个源文件的运行配置。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use winc_config::RunConfig;
use winc_editor::Document;
use winc_i18n::t;

use super::super::input::context_menu::MenuTarget;
use super::super::terminal::run::RunEntry;
use super::*;

pub(crate) type MainLines = RefCell<HashMap<DocumentId, (u64, Rc<[usize]>)>>;

/// 帧中的命中点。用文档标识而不是当前窗格，避免在分栏打开另一个文件的配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JavaRunSpot {
    pub(crate) doc: DocumentId,
    pub(crate) revision: u64,
    pub(crate) line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaRunMenu {
    spot: JavaRunSpot,
    root: PathBuf,
    pub(crate) profiles: Vec<RunConfig>,
}

/// 用户选择的确切配置；不因菜单排序、工作区切换或弹窗期间编辑而改成另一项。
#[derive(Debug, Clone)]
pub struct JavaRunSelection {
    spot: JavaRunSpot,
    root: PathBuf,
    config: RunConfig,
}

impl JavaRunMenu {
    pub(in crate::app) fn selection(&self, index: usize) -> Option<JavaRunSelection> {
        Some(JavaRunSelection {
            spot: self.spot,
            root: self.root.clone(),
            config: self.profiles.get(index)?.clone(),
        })
    }
}

fn owner<'a>(file: &Path, folders: impl Iterator<Item = &'a Path>) -> Option<&'a Path> {
    folders
        .filter(|folder| file.starts_with(folder))
        .max_by_key(|folder| folder.components().count())
}

fn profiles<'a>(
    entries: &'a [RunEntry],
    root: &'a Path,
    relative: &'a Path,
) -> impl Iterator<Item = &'a RunEntry> {
    entries.iter().filter(move |entry| {
        entry.folder == root
            && !entry.detected
            && entry.install.is_none()
            && entry.plugin.is_none()
            && entry.config.java_main.as_deref().map(Path::new) == Some(relative)
    })
}

fn exact_profile<'a>(
    entries: &'a [RunEntry],
    root: &'a Path,
    relative: &'a Path,
    selected: &RunConfig,
) -> Option<&'a RunEntry> {
    profiles(entries, root, relative).find(|entry| &entry.config == selected)
}

impl App {
    fn java_run_source<'a>(&'a self, doc: &'a Document) -> Option<(&'a Path, &'a Path)> {
        let file = doc.path.as_deref()?;
        if !self.terminal_enabled() || file.extension()?.to_str()? != "java" {
            return None;
        }
        let root = owner(file, self.editor.workspace.as_ref()?.folders())?;
        Some((root, file.strip_prefix(root).ok()?))
    }

    /// 每个文档版本只扫描一次，并且只扫描已配置入口的普通 Java 文件。
    pub(crate) fn java_run_lines(&self, doc: &Document) -> Option<Rc<[usize]>> {
        let (root, relative) = self.java_run_source(doc)?;
        profiles(&self.run.list, root, relative).next()?;
        let mut cache = self.caches.java_main_lines.borrow_mut();
        if let Some((revision, lines)) = cache.get(&doc.id)
            && *revision == doc.revision
        {
            return Some(Rc::clone(lines));
        }
        let rope = doc.text().rope()?;
        if rope.len_bytes() > 1024 * 1024 {
            return None;
        }
        let stem = relative.file_stem()?.to_str()?;
        let lines: Rc<[usize]> = super::java_main::main_lines(&rope.to_string(), stem).into();
        cache.retain(|id, _| self.editor.document(*id).is_some());
        cache.insert(doc.id, (doc.revision, Rc::clone(&lines)));
        Some(lines)
    }

    fn java_run_at(&self, spot: JavaRunSpot) -> Option<(&Path, &Path)> {
        let doc = self.editor.document(spot.doc)?;
        if doc.revision != spot.revision
            || self.java_run_lines(doc)?.binary_search(&spot.line).is_err()
        {
            return None;
        }
        self.java_run_source(doc)
    }

    pub(in crate::app) fn open_java_run_menu(&mut self, spot: JavaRunSpot, at: (f32, f32)) {
        let Some((root, relative)) = self.java_run_at(spot) else {
            return;
        };
        let menu = JavaRunMenu {
            spot,
            root: root.to_path_buf(),
            profiles: profiles(&self.run.list, root, relative)
                .map(|e| e.config.clone())
                .collect(),
        };
        self.open_context_menu(MenuTarget::JavaRun(menu), at);
    }

    pub(in crate::app) fn run_java_profile(&mut self, menu: JavaRunMenu, index: usize) {
        if let Some(selection) = menu.selection(index) {
            self.load_java_run(selection, false);
        }
    }

    pub(in crate::app) fn approved_java_run(&mut self, selection: JavaRunSelection) {
        // 系统确认框显示期间，源文件或运行配置仍可能被外部修改。
        self.load_java_run(selection, true);
    }

    fn load_java_run(&mut self, selection: JavaRunSelection, approved: bool) {
        self.reload_run_configs_then(move |app| {
            let entry = app
                .java_run_at(selection.spot)
                .and_then(|(root, relative)| {
                    if root != selection.root {
                        return None;
                    }
                    exact_profile(&app.run.list, root, relative, &selection.config).cloned()
                });
            match entry {
                Some(entry) if approved => app.approved_run(entry),
                Some(entry) => app.confirm_run_entry(entry, move |_| {
                    UserEvent::JavaRunApproved(Box::new(selection.clone()))
                }),
                None => app.notify(NoticeKind::Warning, t!("terminal-java-run-stale")),
            }
        });
    }

    /// 同一文档可以在两个窗格显示；悬停提示必须取实际指针所在的那个矩形。
    pub(crate) fn hovered_java_run(&self, spot: JavaRunSpot) -> Option<Rect> {
        let (x, y) = self.mouse_position();
        self.hits
            .java_runs
            .iter()
            .find_map(|(rect, hit)| (*hit == spot && rect.contains(x, y)).then_some(*rect))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(root: &str, command: &str, bound: bool) -> RunEntry {
        RunEntry {
            folder: root.into(),
            config: RunConfig {
                name: "Run".into(),
                command: command.into(),
                args: vec![],
                cwd: None,
                env: vec![],
                java_main: bound.then(|| "src/Main.java".into()),
            },
            detected: false,
            install: None,
            plugin: None,
        }
    }

    #[test]
    fn only_profiles_matching_the_exact_root_and_source_are_offered() {
        let entries = [
            entry("/other", "other", true),
            entry("/root", "mvn deploy", false),
            entry("/root", "java Main.java", true),
        ];
        let root = Path::new("/root");
        assert_eq!(
            owner(
                Path::new("/root/nested/src/Main.java"),
                [root, Path::new("/root/nested")].into_iter()
            ),
            Some(Path::new("/root/nested"))
        );
        let listed: Vec<_> = profiles(&entries, root, Path::new("src/Main.java")).collect();
        assert_eq!(listed, [&entries[2]]);
        assert!(
            profiles(&entries, root, Path::new("other/Main.java"))
                .next()
                .is_none()
        );
    }

    #[test]
    fn revalidation_never_runs_a_deleted_or_replaced_profile() {
        let original = entry("/root", "java Main.java", true);
        let replacement = entry("/root", "java Changed.java", true);
        let same_name = entry("/other", &original.config.command, true);
        let other = entry("/root", "mvn deploy", false);
        let root = &original.folder;
        let relative = Path::new("src/Main.java");
        let reordered = [other, original.clone(), same_name.clone()];
        assert_eq!(
            exact_profile(&reordered, root, relative, &original.config),
            Some(&original)
        );
        assert!(exact_profile(&[same_name.clone()], root, relative, &original.config).is_none());
        assert!(
            exact_profile(&[same_name, replacement], root, relative, &original.config).is_none()
        );
    }
}
