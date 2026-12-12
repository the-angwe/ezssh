//! Headless end-to-end tests of the shell: the real [`App`] on a fresh
//! database in a temp dir, driven through egui_kittest (AccessKit queries,
//! synthetic input). Local shell tabs run real PTYs, so these are Unix
//! only, like `ezssh-core/tests/api_local.rs`.
//!
//! `EZSSH_UI_SHOTS=<dir> cargo test -p ezssh-app ui_tests` also renders the
//! screens to `<dir>/<name>.png` with wgpu.

#![cfg(unix)]

// Phase 5 dialog tests, one file per dialog group; they use the helpers
// below.
mod credentials;
mod data;
mod focus_order;
mod sessions;
mod sftp;
mod update;
mod vault;

use std::time::{Duration, Instant};

use egui::{Event, Modifiers, PointerButton, Pos2, Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use crate::app::{App, Options, Screen};
use crate::tabs::{TabStatus, ViewMode};

pub(crate) const PASSWORD: &str = "correct horse battery";

pub(crate) struct Env {
    pub(crate) _dir: tempfile::TempDir,
    pub(crate) h: Harness<'static, App>,
}

pub(crate) fn start() -> Env {
    start_with(None)
}

/// [`start`] with an updater (update tests).
pub(crate) fn start_with(updater: Option<ezssh_core::updater::Config>) -> Env {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("ezterm.sqlite");
    let h = Harness::builder()
        .with_size(vec2(1280.0, 800.0))
        // Real-time-ish frames: egui counts two clicks as a double-click
        // only within 0.3 s, and kittest's default step is 0.25 s.
        .with_step_dt(1.0 / 60.0)
        .build_eframe(move |cc| {
            cc.egui_ctx.add_font_provider(std::sync::Arc::new(
                egui_system_font_provider::SystemFontProvider::new(),
            ));
            App::new(
                &cc.egui_ctx,
                Options {
                    db_path: db_path.clone(),
                    updater: updater.clone(),
                },
            )
            .expect("app starts")
        });
    Env { _dir: dir, h }
}

/// Step frames until `cond` holds (async core calls finish on other
/// threads), or fail after `secs`.
pub(crate) fn wait(
    h: &mut Harness<'static, App>,
    secs: u64,
    what: &str,
    cond: impl Fn(&App) -> bool,
) {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        h.step();
        if cond(h.state()) {
            h.step();
            return;
        }
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

pub(crate) fn shot(h: &mut Harness<'static, App>, name: &str) {
    let Ok(dir) = std::env::var("EZSSH_UI_SHOTS") else {
        return;
    };
    h.run_steps(10);
    match h.render() {
        Ok(img) => {
            let path = std::path::Path::new(&dir).join(format!("app-{name}.png"));
            img.save(&path)
                .unwrap_or_else(|e| panic!("saving {}: {e}", path.display()));
            eprintln!("wrote {}", path.display());
        }
        Err(e) => panic!("render failed: {e}"),
    }
}

pub(crate) fn type_into(h: &mut Harness<'static, App>, index: usize, text: &str) {
    let fields: Vec<_> = h.query_all_by_role(Role::PasswordInput).collect();
    let field = fields
        .get(index)
        .unwrap_or_else(|| panic!("password field {index} missing ({} found)", fields.len()));
    field.click();
    field.type_text(text);
    h.run_steps(2);
}

/// Create the vault and wait for the workspace with the seeded sessions.
pub(crate) fn unlock_fresh(env: &mut Env) {
    let h = &mut env.h;
    h.run_steps(3);
    assert!(
        h.query_by_label("Set master password").is_some(),
        "first run shows vault creation"
    );
    shot(h, "first-run");
    type_into(h, 0, PASSWORD);
    type_into(h, 1, PASSWORD);
    h.get_by_label("Create vault").click();
    wait(h, 20, "main screen", |a| matches!(a.screen, Screen::Main));
    wait(h, 20, "seeded local shells", |a| {
        a.sidebar.sessions.iter().any(|s| s.session_kind == "local")
    });
}

/// Everything in the tab's terminal, scrollback included.
pub(crate) fn screen_text(h: &mut Harness<'static, App>, tab: u64) -> String {
    let term = &mut h.state_mut().terms.get_mut(&tab).expect("terminal").term;
    term.select_all();
    term.selection_text().unwrap_or_default()
}

/// Pick a view mode from the strip's Layout menu.
pub(crate) fn pick_layout(h: &mut Harness<'static, App>, label: &str) {
    h.get_by_label("Layout").click();
    h.run_steps(2);
    h.get_by_label(label).click();
    h.run_steps(3);
}

/// Pick an entry of the sidebar's ＋ menu ("New session", "New folder", …).
pub(crate) fn sidebar_new(h: &mut Harness<'static, App>, label: &str) {
    h.get_by_label("New").click();
    h.run_steps(2);
    h.get_by_label(label).click();
    h.run_steps(3);
}

pub(crate) fn first_local(h: &Harness<'static, App>) -> String {
    h.state()
        .sidebar
        .sessions
        .iter()
        .find(|s| s.session_kind == "local")
        .expect("a local shell session")
        .name
        .clone()
}

pub(crate) fn open_local(h: &mut Harness<'static, App>) -> u64 {
    // Out of egui's multi-click window, so the next two clicks are a
    // double-click and not the end of a triple.
    h.run_steps(30);
    let name = first_local(h);
    let before = h.state().tabs.tabs.len();
    h.get_by_role_and_label(Role::TreeItem, &name).click(); // select
    // Double-click opens a tab.
    let rect = h.get_by_role_and_label(Role::TreeItem, &name).rect();
    for _ in 0..2 {
        h.event(Event::PointerMoved(rect.center()));
        h.event(Event::PointerButton {
            pos: rect.center(),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        h.event(Event::PointerButton {
            pos: rect.center(),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    wait(h, 5, "tab opened", |a| a.tabs.tabs.len() == before + 1);
    let id = h.state().tabs.active.expect("new tab is active");
    wait(h, 15, "local shell connected", move |a| {
        a.tabs
            .get(id)
            .is_some_and(|t| t.status == TabStatus::Connected)
    });
    id
}

#[test]
fn first_run_unlock_open_tab_lock_and_unlock() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    assert!(
        h.query_by_role_and_label(Role::TreeItem, "Local Shells")
            .is_some(),
        "seeded folder in the tree"
    );
    shot(h, "main-empty");

    let tab = open_local(h);
    assert!(
        h.state().tabs.sidebar_collapsed,
        "opening a tab collapses the sidebar"
    );
    assert!(h.query_by_role(Role::Tab).is_some());
    // The shell answers a command through the PTY path.
    h.state().terms[&tab]
        .term
        .write(b"echo ezssh-$((40+2))\r".to_vec());
    let until = Instant::now() + Duration::from_secs(10);
    while !screen_text(h, tab).contains("ezssh-42") {
        assert!(Instant::now() < until, "no command output");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    shot(h, "tab-local-shell");

    // Lock: the unlock screen covers the window, the tab stays connected.
    let conn = h.state().tabs.get(tab).and_then(|t| t.connection_id);
    h.get_by_label("Lock vault").click();
    wait(
        h,
        5,
        "unlock screen",
        |a| matches!(&a.screen, Screen::Unlock(u) if !u.first_run),
    );
    assert!(h.query_by_label("Unlock ezSsh").is_some());
    shot(h, "locked");
    type_into(h, 0, "wrong password");
    h.get_by_label("Unlock").click();
    wait(
        h,
        10,
        "bad password message",
        |a| matches!(&a.screen, Screen::Unlock(u) if u.error().is_some()),
    );
    assert!(h.query_by_label("Incorrect master password").is_some());
    // Select the wrong text and type the right password over it.
    h.get_by_role(Role::PasswordInput).click();
    h.key_press_modifiers(Modifiers::COMMAND, egui::Key::A);
    h.run_steps(1);
    // No click here: it would drop the selection.
    h.get_by_role(Role::PasswordInput).type_text(PASSWORD);
    h.run_steps(2);
    h.get_by_label("Unlock").click();
    wait(h, 10, "main again", |a| matches!(a.screen, Screen::Main));
    let still = h.state().tabs.get(tab).map(|t| (t.status, t.connection_id));
    assert_eq!(
        still,
        Some((TabStatus::Connected, conn)),
        "the connection survived the lock"
    );
}

#[test]
fn view_modes_cascade_and_minimize() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let tabs: Vec<u64> = (0..3)
        .map(|_| {
            h.state_mut().tabs.sidebar_collapsed = false;
            h.run_steps(2);
            open_local(h)
        })
        .collect();
    assert_eq!(h.state().tabs.active, Some(tabs[2]));

    for (label, mode) in [
        ("Tile horizontal", ViewMode::TileH),
        ("Tile vertical", ViewMode::TileV),
        ("Auto-arrange", ViewMode::Auto),
    ] {
        pick_layout(h, label);
        assert_eq!(h.state().tabs.view_mode, mode);
        shot(h, &format!("mode-{}", mode.id()));
    }

    // Tile grid asks for the layout first.
    pick_layout(h, "Tile grid…");
    assert!(h.query_by_label("Tile grid").is_some(), "grid dialog open");
    shot(h, "tile-grid-dialog");
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().tabs.view_mode, ViewMode::TileGrid);

    // Cascade: minimise the top frame, restore it from the strip.
    pick_layout(h, "Cascade");
    shot(h, "mode-cascade");
    let minimize: Vec<_> = h.query_all_by_label("Minimize").collect();
    assert_eq!(minimize.len(), 3, "one chrome per frame");
    let top = *h.state().tabs.z_order().last().unwrap();
    let top_min = minimize
        .iter()
        .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap();
    top_min.click();
    h.run_steps(3);
    assert!(
        h.state().tabs.is_minimized(top),
        "the bottom-most chrome belongs to the top frame (staircase)"
    );
    shot(h, "cascade-minimized");
    let name = h.state().tabs.get(top).unwrap().session.name.clone();
    h.get_by_label(&format!("Restore {name}")).click();
    h.run_steps(3);
    assert!(!h.state().tabs.is_minimized(top));

    // Drag the top frame by its title bar.
    let before = h.state().tabs.cascade[&top];
    let maxes: Vec<_> = h.query_all_by_label("Maximize").map(|n| n.rect()).collect();
    let bar = maxes
        .iter()
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap();
    let from = Pos2::new(bar.left() - 200.0, bar.center().y);
    drag(h, from, from + vec2(120.0, 80.0));
    let after = h.state().tabs.cascade[&top];
    assert_eq!(
        (after.x - before.x, after.y - before.y),
        (120.0, 80.0),
        "frame moved with the pointer"
    );
    shot(h, "cascade-dragged");

    // Ctrl+Shift+W cycles (cascade → auto) while no terminal has focus.
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, egui::Key::W);
    h.run_steps(3);
    assert_eq!(h.state().tabs.view_mode, ViewMode::Auto);
}

/// Press at `from`, move in steps to `to`, release.
pub(crate) fn drag(h: &mut Harness<'static, App>, from: Pos2, to: Pos2) {
    h.event(Event::PointerMoved(from));
    h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    for i in 1..=10 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 10.0)));
        h.step();
    }
    h.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
}

#[test]
fn sidebar_resize_persists() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let strip = h.get_by_label("Resize sidebar").rect();
    assert!(
        (strip.right() - crate::layout::SIDEBAR_DEFAULT).abs() <= 1.0,
        "default width, got {}",
        strip.right()
    );
    drag(h, strip.center(), strip.center() + vec2(100.0, 0.0));
    assert_eq!(
        h.state().layout.sidebar_width,
        crate::layout::SIDEBAR_DEFAULT + 100.0
    );
    let path = crate::layout::path_for(&env._dir.path().join("ezterm.sqlite"));
    assert_eq!(
        crate::layout::load(&path).sidebar_width,
        crate::layout::SIDEBAR_DEFAULT + 100.0,
        "saved on release"
    );
    // Never past the maximum.
    let strip = env.h.get_by_label("Resize sidebar").rect();
    drag(
        &mut env.h,
        strip.center(),
        strip.center() + vec2(900.0, 0.0),
    );
    assert_eq!(
        env.h.state().layout.sidebar_width,
        crate::layout::SIDEBAR_MAX
    );
}

#[test]
fn folder_create_drag_drop_and_close_confirm() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;

    sidebar_new(h, "New folder");
    h.get_by_role_and_label(Role::TextInput, "Folder name")
        .type_text("Servers");
    h.get_by_label("Create").click();
    wait(h, 10, "folder created", |a| {
        a.sidebar.folders.iter().any(|f| f.name == "Servers")
    });
    h.run_steps(2);
    let folder = h
        .state()
        .sidebar
        .folders
        .iter()
        .find(|f| f.name == "Servers")
        .unwrap()
        .id;

    // Drag the first local shell onto the folder row.
    let name = first_local(h);
    let from = h
        .get_by_role_and_label(Role::TreeItem, &name)
        .rect()
        .center();
    let to = h
        .get_by_role_and_label(Role::TreeItem, "Servers")
        .rect()
        .center();
    h.event(Event::PointerMoved(from));
    h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    for i in 1..=10 {
        let p = from + (to - from) * (i as f32 / 10.0);
        h.event(Event::PointerMoved(p));
        h.step();
    }
    h.run_steps(2);
    assert_eq!(
        h.state().sidebar.target_for_test(),
        Some(crate::views::sidebar::DropSlot::IntoFolder(folder))
    );
    shot(h, "sidebar-drag");
    h.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    let n = name.clone();
    wait(h, 10, "session moved", move |a| {
        a.sidebar
            .sessions
            .iter()
            .any(|s| s.name == n && s.folder_id == Some(folder))
    });

    // Root context menu: every item is live now.
    let tree = h.get_by_role_and_label(Role::TreeItem, "Servers").rect();
    let below = Pos2::new(tree.center().x, 600.0);
    h.event(Event::PointerMoved(below));
    h.event(Event::PointerButton {
        pos: below,
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.event(Event::PointerButton {
        pos: below,
        button: PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    assert!(!h.get_by_label("Backup…").accesskit_node().is_disabled());
    assert!(!h.get_by_label("Settings…").accesskit_node().is_disabled());
    shot(h, "sidebar-root-menu");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);

    // Closing a connected tab asks first.
    let tab = open_local(h);
    h.state_mut().request_close_tab(tab);
    h.run_steps(3);
    // The tab's ✕ and the dialog's button share the label "Close tab";
    // the dialog's is the one below the strip.
    assert!(
        h.query_by_label("This tab is connected. Closing it ends the session.")
            .is_some(),
        "confirmation shown"
    );
    shot(h, "close-confirm");
    let buttons: Vec<_> = h.query_all_by_label("Close tab").collect();
    buttons
        .iter()
        .find(|n| n.rect().top() > 100.0)
        .expect("dialog button")
        .click();
    h.run_steps(3);
    assert!(h.state().tabs.get(tab).is_none());
}

#[test]
fn sidebar_stays_open_when_collapse_on_open_is_off() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    assert!(h.state().settings.bool("sessions.collapseSidebarOnOpen"));
    h.get_by_label("Settings").click();
    h.run_steps(3);
    h.get_by_label("Sessions").click();
    h.run_steps(3);
    shot(h, "settings-sessions");
    h.get_by_role_and_label(Role::Switch, "Hide the sessions sidebar when a tab opens")
        .click();
    h.run_steps(2);
    assert!(!h.state().settings.bool("sessions.collapseSidebarOnOpen"));
    h.state_mut().dialogs.settings = None;
    h.run_steps(2);

    open_local(h);
    assert!(
        !h.state().tabs.sidebar_collapsed,
        "the sidebar stays open with the setting off"
    );
}

#[test]
fn settings_write_through_and_theme() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    h.get_by_label("Settings").click();
    h.run_steps(3);
    shot(h, "settings-appearance");
    h.get_by_label("Terminal").click();
    h.run_steps(3);
    shot(h, "settings-terminal");
    h.get_by_role_and_label(Role::Switch, "Copy on select")
        .click();
    h.run_steps(2);
    assert!(h.state().settings.bool("terminal.copyOnSelect"));
    assert!(
        h.state().term_style.copy_on_select,
        "applied to the terminal style"
    );
    wait(h, 10, "stored", |a| {
        a.core
            .block_on(|st| async move {
                ezssh_core::api::settings::settings_get(&st, "terminal.copyOnSelect".into()).await
            })
            .ok()
            .flatten()
            .as_deref()
            == Some("true")
    });

    // Font family: the installed-font list, then Custom… with a text box.
    let family = crate::font_presets::choices()
        .iter()
        .map(|(v, _)| v.clone())
        .find(|v| !v.is_empty());
    if let Some(family) = family {
        font_combo(h, "(default)").click();
        h.run_steps(3);
        shot(h, "settings-font-list");
        h.get_by_role_and_label(Role::Button, &family).click();
        h.run_steps(3);
        assert_eq!(h.state().settings.str("terminal.fontFamily"), family);
        font_combo(h, &family).click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Custom…")
            .scroll_to_me();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Custom…").click();
        h.run_steps(3);
        assert_eq!(
            h.state().settings.str("terminal.fontFamily"),
            family,
            "Custom… keeps the value until typed"
        );
        let field = h.get_by_role_and_label(Role::TextInput, "Custom font family");
        field.click();
        h.run_steps(1);
        h.key_press_modifiers(Modifiers::COMMAND, egui::Key::A);
        h.get_by_role_and_label(Role::TextInput, "Custom font family")
            .type_text("Iosevka Term");
        h.run_steps(3);
        assert_eq!(
            h.state().settings.str("terminal.fontFamily"),
            "Iosevka Term"
        );
        shot(h, "settings-font-custom");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
    }
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().dialogs.settings.is_none(), "Escape closes");

    h.get_by_label("Light theme").click();
    h.run_steps(3);
    assert_eq!(h.state().theme, crate::style::Theme::Light);
    shot(h, "main-light");
    wait(h, 10, "theme stored", |a| {
        a.core
            .block_on(|st| async move {
                ezssh_core::api::settings::settings_get(&st, "theme".into()).await
            })
            .ok()
            .flatten()
            .as_deref()
            == Some("light")
    });
}

/// The combo box showing `value` (the family select has no label of its own).
fn font_combo<'h>(h: &'h Harness<'static, App>, value: &str) -> egui_kittest::Node<'h> {
    h.query_all_by_role(Role::ComboBox)
        .find(|n| n.accesskit_node().value().as_deref() == Some(value))
        .unwrap_or_else(|| panic!("combo box showing {value}"))
}

#[test]
fn idle_lock_host_key_and_paste_confirm() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let tab = open_local(h);

    // Host-key prompt (an SSH tab would get it from the connect error).
    h.state_mut().terms.get_mut(&tab).unwrap().host_key = Some(crate::conn::HostKeyPrompt {
        mismatch: true,
        fingerprint: "SHA256:newnewnew".into(),
        expected: Some("SHA256:oldoldold".into()),
    });
    h.run_steps(3);
    assert!(h.query_by_label("Host key changed!").is_some());
    assert!(
        h.query_by_label("SHA256:oldoldold").is_some()
            && h.query_by_label("SHA256:newnewnew").is_some()
    );
    shot(h, "host-key-mismatch");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().terms[&tab].host_key.is_none());
    assert_eq!(h.state().tabs.get(tab).unwrap().status, TabStatus::Closed);

    // Reconnect from the overlay card.
    h.get_by_label("Reconnect").click();
    wait(h, 15, "reconnected", move |a| {
        a.tabs
            .get(tab)
            .is_some_and(|t| t.status == TabStatus::Connected)
    });

    // Multi-line paste waits for a yes, then reaches the shell.
    h.state_mut().dialogs.paste = Some((tab, "echo one-$((1+1))\necho two-$((1+2))\n".into(), 2));
    h.run_steps(3);
    assert!(h.query_by_label("Paste multiple lines?").is_some());
    shot(h, "paste-confirm");
    h.get_by_label("Paste").click();
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let text = screen_text(h, tab);
        if text.contains("one-2") && text.contains("two-3") {
            break;
        }
        assert!(Instant::now() < until, "pasted lines did not run");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }

    // Idle auto-lock: one minute of silence with the setting at 1.
    h.state_mut()
        .settings
        .set("security.idleLockMinutes", crate::settings::Value::Int(1));
    h.state_mut().last_input = Instant::now() - Duration::from_secs(61);
    h.run_steps(2);
    assert!(
        matches!(h.state().screen, Screen::Unlock(_)),
        "locked after the idle limit"
    );
    assert!(
        h.state()
            .tabs
            .get(tab)
            .is_some_and(|t| t.status == TabStatus::Connected),
        "tab kept"
    );
}

/// Right-click at `pos` (press and release).
pub(crate) fn right_click(h: &mut Harness<'static, App>, pos: Pos2) {
    h.event(Event::PointerMoved(pos));
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
}

#[test]
fn tab_header_right_click_opens_terminal_menu() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let tabs: Vec<u64> = (0..2)
        .map(|_| {
            h.state_mut().tabs.sidebar_collapsed = false;
            h.run_steps(2);
            open_local(h)
        })
        .collect();
    assert_eq!(h.state().tabs.active, Some(tabs[1]));
    assert!(h.query_by_label("Select All").is_none(), "no menu yet");

    // Tab strip: the first (inactive) tab becomes active and shows its menu.
    let first = h
        .query_all_by_role(Role::Tab)
        .map(|n| n.rect())
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .expect("a tab in the strip");
    right_click(h, first.center());
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[0]),
        "right-click activates the tab"
    );
    assert!(
        h.query_by_label("Select All").is_some(),
        "terminal menu open"
    );
    shot(h, "tab-header-menu");
    h.get_by_label("Select All").click();
    h.run_steps(3);
    assert!(
        h.query_by_label("Select All").is_none(),
        "menu closed after a pick"
    );
    assert!(
        h.state().terms[&tabs[0]].term.has_selection(),
        "the pick acted on that tab's terminal"
    );
    assert!(!h.state().terms[&tabs[1]].term.has_selection());

    // Cascade title bar.
    pick_layout(h, "Cascade");
    let top = *h.state().tabs.z_order().last().unwrap();
    let maxes: Vec<_> = h.query_all_by_label("Maximize").map(|n| n.rect()).collect();
    let bar = maxes
        .iter()
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap();
    right_click(h, Pos2::new(bar.left() - 200.0, bar.center().y));
    assert_eq!(h.state().tabs.active, Some(top));
    assert_eq!(
        h.query_all_by_label("Select All").count(),
        1,
        "one menu: the frame under the title bar does not take the click"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_label("Select All").is_none(), "Escape closes");
}

/// Alt+1…Alt+9 pick a tab on Linux and Windows, also while a terminal
/// has the keyboard, and the digit does not reach the shell.
#[test]
fn alt_digit_picks_tabs() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let tabs: Vec<u64> = (0..3)
        .map(|_| {
            h.state_mut().tabs.sidebar_collapsed = false;
            h.run_steps(2);
            open_local(h)
        })
        .collect();
    assert_eq!(h.state().tabs.active, Some(tabs[2]));
    assert!(
        h.state().mdi.term_focused,
        "the new tab's terminal has the keyboard"
    );

    // As egui-winit delivers it: the key, then the digit as text, in one
    // frame (the harness's queue would run a frame per event).
    h.input_mut().events.extend([
        egui::Event::ModifiersChanged(Modifiers::ALT),
        egui::Event::Key {
            key: egui::Key::Num1,
            physical_key: Some(egui::Key::Num1),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::ALT,
        },
        egui::Event::Text("1".into()),
        egui::Event::ModifiersChanged(Modifiers::NONE),
    ]);
    h.step();
    h.run_steps(3);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[0]),
        "Alt+1 picks the first tab"
    );
    // The "1" never reached the shell: the command runs as typed.
    h.event(egui::Event::Text("echo alt-$((40+2))".into()));
    h.key_press(egui::Key::Enter);
    let until = Instant::now() + Duration::from_secs(10);
    while !screen_text(h, tabs[0]).contains("alt-42") {
        assert!(
            Instant::now() < until,
            "no command output:\n{}",
            screen_text(h, tabs[0])
        );
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }

    h.key_press_modifiers(Modifiers::ALT, egui::Key::Num2);
    h.run_steps(2);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[1]),
        "Alt+2 picks the second tab"
    );
    h.key_press_modifiers(Modifiers::ALT, egui::Key::Num9);
    h.run_steps(2);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[2]),
        "Alt+9 picks the last tab"
    );
    h.key_press_modifiers(Modifiers::ALT, egui::Key::Num5);
    h.run_steps(2);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[2]),
        "Alt+5 with three tabs: no change"
    );
}

/// Tab cards in the strip, left to right.
fn strip_tabs(h: &Harness<'static, App>) -> Vec<egui::Rect> {
    let mut rects: Vec<egui::Rect> = h.query_all_by_role(Role::Tab).map(|n| n.rect()).collect();
    rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
    rects
}

/// The wheel over the tab strip steps through the tabs (no wrap); a
/// dragged card follows the pointer, the others make room, and the drop
/// reorders; Escape puts it back.
#[test]
fn tab_strip_wheel_and_drag() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let tabs: Vec<u64> = (0..3)
        .map(|_| {
            h.state_mut().tabs.sidebar_collapsed = false;
            h.run_steps(2);
            open_local(h)
        })
        .collect();
    let ids = |h: &Harness<'static, App>| -> Vec<u64> {
        h.state().tabs.tabs.iter().map(|t| t.id).collect()
    };
    assert_eq!(ids(h), tabs);
    let cards = strip_tabs(h);
    assert_eq!(cards.len(), 3);
    let notch = |h: &mut Harness<'static, App>, y: f32| {
        h.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(2);
    };

    // Wheel up: previous tab, down: next, no wrap at either end.
    h.event(Event::PointerMoved(cards[1].center()));
    h.run_steps(2);
    notch(h, 1.0);
    assert_eq!(h.state().tabs.active, Some(tabs[1]), "wheel up = previous");
    notch(h, 1.0);
    assert_eq!(h.state().tabs.active, Some(tabs[0]));
    notch(h, 1.0);
    assert_eq!(h.state().tabs.active, Some(tabs[0]), "no wrap at the start");
    notch(h, -1.0);
    notch(h, -1.0);
    notch(h, -1.0);
    assert_eq!(h.state().tabs.active, Some(tabs[2]), "no wrap at the end");
    // Outside the strip the wheel does not switch tabs.
    h.event(Event::PointerMoved(egui::pos2(640.0, 500.0)));
    h.run_steps(2);
    notch(h, 1.0);
    assert_eq!(h.state().tabs.active, Some(tabs[2]));

    // Drag the first card halfway over the second: the second slides left
    // and the dragged card sits under the pointer.
    let from = cards[0].center();
    let mid = from + vec2(cards[0].width() * 0.75, 0.0);
    h.event(Event::PointerMoved(from));
    h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    for i in 1..=10 {
        h.event(Event::PointerMoved(from + (mid - from) * (i as f32 / 10.0)));
        h.step();
    }
    h.run_steps(30);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[0]),
        "a dragged tab comes to the front"
    );
    let now = strip_tabs(h);
    assert!(
        (now[0].left() - cards[0].left()).abs() < 2.0,
        "the second card took the first slot: {now:?}"
    );
    assert!(
        (now[1].center().x - mid.x).abs() < 2.0,
        "the dragged card follows the pointer: {now:?} vs {mid:?}"
    );
    shot(h, "tab-drag");
    // Escape cancels: the order stays and the cards ease back.
    h.key_press(egui::Key::Escape);
    h.event(Event::PointerButton {
        pos: mid,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(30);
    assert_eq!(ids(h), tabs, "Escape cancels the move");
    let back = strip_tabs(h);
    for (a, b) in back.iter().zip(&cards) {
        assert!((a.left() - b.left()).abs() < 1.0, "{back:?} vs {cards:?}");
    }

    // Drag the first card past the last: it lands at the end.
    drag(h, cards[0].center(), cards[2].center() + vec2(20.0, 0.0));
    h.run_steps(30);
    assert_eq!(ids(h), vec![tabs[1], tabs[2], tabs[0]]);
    let after = strip_tabs(h);
    for (a, b) in after.iter().zip(&cards) {
        assert!((a.left() - b.left()).abs() < 1.0, "{after:?} vs {cards:?}");
    }
    // And back to the front.
    drag(h, after[2].center(), after[0].center() - vec2(40.0, 0.0));
    h.run_steps(30);
    assert_eq!(ids(h), tabs);
}

/// macOS chords (`Modifiers::MAC_CMD`, which egui reports only there):
/// ⌘N / ⌘, open dialogs, ⇧⌘[ / ⇧⌘] / ⌘1 pick tabs, ⌘W closes one.
#[test]
fn mac_command_chords() {
    let mut env = start();
    unlock_fresh(&mut env);
    let h = &mut env.h;
    let tabs: Vec<u64> = (0..2)
        .map(|_| {
            h.state_mut().tabs.sidebar_collapsed = false;
            h.run_steps(2);
            open_local(h)
        })
        .collect();
    assert_eq!(h.state().tabs.active, Some(tabs[1]));

    h.key_press_modifiers(
        Modifiers::MAC_CMD | Modifiers::SHIFT,
        egui::Key::OpenBracket,
    );
    h.run_steps(2);
    assert_eq!(h.state().tabs.active, Some(tabs[0]), "⇧⌘[ steps back");
    h.key_press_modifiers(
        Modifiers::MAC_CMD | Modifiers::SHIFT,
        egui::Key::CloseBracket,
    );
    h.run_steps(2);
    assert_eq!(h.state().tabs.active, Some(tabs[1]), "⇧⌘] steps forward");
    h.key_press_modifiers(Modifiers::MAC_CMD, egui::Key::Num1);
    h.run_steps(2);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[0]),
        "⌘1 picks the first tab"
    );
    h.key_press_modifiers(Modifiers::MAC_CMD, egui::Key::Num9);
    h.run_steps(2);
    assert_eq!(
        h.state().tabs.active,
        Some(tabs[1]),
        "⌘9 picks the last tab"
    );

    h.key_press_modifiers(Modifiers::MAC_CMD, egui::Key::N);
    h.run_steps(2);
    assert!(
        h.state().dialogs.session.is_some(),
        "⌘N opens the session dialog"
    );
    h.state_mut().dialogs.session = None;
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::MAC_CMD, egui::Key::Comma);
    h.run_steps(2);
    assert!(
        h.state().dialogs.settings.is_some(),
        "⌘, opens the settings"
    );
    h.state_mut().dialogs.settings = None;
    h.run_steps(2);

    let before = h.state().tabs.tabs.len();
    h.key_press_modifiers(Modifiers::MAC_CMD, egui::Key::W);
    h.run_steps(3);
    let closed = h.state().tabs.tabs.len() == before - 1 || h.state().tabs.pending_close.is_some();
    assert!(closed, "⌘W closes the active tab (or asks first)");
}
