use crate::ui::detail::{DetailAction, DetailPanel};
use crate::ui::queue_view::{QueueUiAction, QueueView};
use crate::ui::{
    ALL_CARD_CLASSES, card_css_class, format_bytes, format_relative_time, kind_display_name,
    kind_icon_name,
};
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CheckButton, DragSource,
    DrawingArea, DropTarget, EventControllerKey, Image, Label, ListBox, ListBoxRow, ListItem,
    ListView, MultiSelection, Orientation, Paned, PolicyType, ScrolledWindow, SearchEntry,
    Separator, SignalListItemFactory, Stack, ToggleButton, gdk, pango,
};
use pf_core::model::{ClipFilter, ClipKind, ClipRecord, now_unix_ms};
use pf_store::{EphemeralStore, Store};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

/// Actions triggered by user interaction inside the Main Window.
#[derive(Debug, Clone)]
pub enum UiAction {
    CopyClip(i64),
    CopyText(String),
    CopyClipsCombined(Vec<i64>),
    DeleteClip(i64),
    DeleteClips(Vec<i64>),
    TogglePin(i64),
    TogglePinClips(Vec<i64>),
    TogglePause,
    ClearUnpinned,
    OpenShortcuts,
    OpenSettings,
    ToggleDarkTheme,
    SaveImageToDownloads(i64),
    OpenImageInViewer(i64),
    OpenUrl(String),
    SetLanguage { clip_id: i64, lang: String },
    SetExpiry { clip_id: i64, secs: Option<u64> },
    AddToQueue(i64),
    AddClipsToQueue(Vec<i64>),
    Queue(QueueUiAction),
    ToggleUniversalPasteShortcut,
    NewSpace,
    EditSpace(i64),
    MoveClipToSpace { clip_id: i64, space_id: i64 },
    PromptMoveClip(i64),
    PromptMoveClips(Vec<i64>),
    PromptRenameClip(i64),
}

#[derive(Debug, Clone, Default)]
struct NavSelection {
    show_queue: bool,
    pinned_only: bool,
    kind: Option<ClipKind>,
    kinds: Vec<ClipKind>,
    space_id: Option<i64>,
}

/// Main PasteFlow application window (1000×640, plain GTK4 following Mint-Y).
pub struct MainWindow {
    window: ApplicationWindow,
    model: gio::ListStore,
    selection: MultiSelection,
    list_view: ListView,
    scrolled: ScrolledWindow,
    search_entry: SearchEntry,
    select_btn: ToggleButton,
    stack: Stack,
    queue_view: Rc<QueueView>,
    queue_badge: Label,
    spaces_list: ListBox,
    spaces_ids: Rc<RefCell<Vec<i64>>>,
    reloading_spaces: Rc<Cell<bool>>,
    paused_banner: Label,
    pause_btn: ToggleButton,
    theme_btn: Button,
    status_label: Label,
    nav_state: Rc<RefCell<NavSelection>>,
    store: Rc<RefCell<Store>>,
    ephemeral: Rc<RefCell<EphemeralStore>>,
    on_action: Rc<dyn Fn(UiAction)>,
}

impl MainWindow {
    pub fn new(
        app: &Application,
        store: Rc<RefCell<Store>>,
        ephemeral: Rc<RefCell<EphemeralStore>>,
        thumbs_dir: PathBuf,
        initial_paused: bool,
        on_action: Rc<dyn Fn(UiAction)>,
    ) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("PasteFlow")
            .default_width(1000)
            .default_height(640)
            .build();
        window.add_css_class("pf-window");

        // Close button hides to tray instead of quitting the resident daemon.
        window.connect_close_request(|w| {
            w.set_visible(false);
            glib::Propagation::Stop
        });

        let root_hbox = GtkBox::new(Orientation::Horizontal, 0);

        // --- Sidebar (fixed 220 px, never expands when content is empty) ---
        let sidebar_box = GtkBox::new(Orientation::Vertical, 4);
        sidebar_box.set_width_request(220);
        sidebar_box.set_hexpand(false);
        sidebar_box.add_css_class("pf-sidebar");

        let brand = Label::new(Some("PasteFlow"));
        brand.set_xalign(0.0);
        brand.add_css_class("pf-brand");
        sidebar_box.append(&brand);

        let nav_list = ListBox::new();
        nav_list.set_selection_mode(gtk4::SelectionMode::Single);
        nav_list.add_css_class("navigation-sidebar");

        let mut nav_targets: Vec<NavSelection> = Vec::new();
        let add_nav_row =
            |list: &ListBox, targets: &mut Vec<NavSelection>, icon: &str, label: &str, nav: NavSelection| {
                let h = GtkBox::new(Orientation::Horizontal, 8);
                h.set_margin_top(4);
                h.set_margin_bottom(4);
                h.set_margin_start(6);
                h.set_margin_end(6);
                let img = Image::from_icon_name(icon);
                let lbl = Label::new(Some(label));
                lbl.set_xalign(0.0);
                h.append(&img);
                h.append(&lbl);
                let row = ListBoxRow::new();
                row.set_child(Some(&h));
                list.append(&row);
                targets.push(nav);
            };

        add_nav_row(
            &nav_list,
            &mut nav_targets,
            "edit-paste-symbolic",
            "All Clips",
            NavSelection::default(),
        );
        add_nav_row(
            &nav_list,
            &mut nav_targets,
            "starred-symbolic",
            "Pinned",
            NavSelection {
                pinned_only: true,
                ..Default::default()
            },
        );

        // Paste Queue row with live count badge
        let queue_badge = Label::new(Some("0"));
        queue_badge.add_css_class("pf-kind-badge");
        {
            let h = GtkBox::new(Orientation::Horizontal, 8);
            h.set_margin_top(4);
            h.set_margin_bottom(4);
            h.set_margin_start(6);
            h.set_margin_end(6);
            let img = Image::from_icon_name("view-list-ordered-symbolic");
            let lbl = Label::new(Some("Paste Queue"));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            h.append(&img);
            h.append(&lbl);
            h.append(&queue_badge);
            let row = ListBoxRow::new();
            row.set_child(Some(&h));
            nav_list.append(&row);
            nav_targets.push(NavSelection {
                show_queue: true,
                ..Default::default()
            });
        }

        let add_section_header = |list: &ListBox, targets: &mut Vec<NavSelection>, title: &str| {
            let lbl = Label::new(Some(title));
            lbl.set_xalign(0.0);
            lbl.add_css_class("pf-section-label");
            let row = ListBoxRow::new();
            row.set_selectable(false);
            row.set_activatable(false);
            row.set_child(Some(&lbl));
            list.append(&row);
            targets.push(NavSelection::default());
        };

        add_section_header(&nav_list, &mut nav_targets, "COLLECTIONS");
        for (icon, name, kind) in [
            ("text-x-generic-symbolic", "Text", ClipKind::Text),
            ("utilities-terminal-symbolic", "Code", ClipKind::Code),
            ("insert-link-symbolic", "Links", ClipKind::Url),
            ("applications-graphics-symbolic", "Colors", ClipKind::Color),
            ("image-x-generic-symbolic", "Images", ClipKind::Image),
            ("folder-documents-symbolic", "Files", ClipKind::Files),
            ("accessories-calculator-symbolic", "Numbers", ClipKind::Number),
        ] {
            add_nav_row(
                &nav_list,
                &mut nav_targets,
                icon,
                name,
                NavSelection {
                    kind: Some(kind),
                    ..Default::default()
                },
            );
        }
        add_nav_row(
            &nav_list,
            &mut nav_targets,
            "contact-new-symbolic",
            "Contacts",
            NavSelection {
                kinds: vec![ClipKind::Email, ClipKind::Phone],
                ..Default::default()
            },
        );

        let nav_scroll_inner = GtkBox::new(Orientation::Vertical, 4);
        nav_scroll_inner.append(&nav_list);

        // Spaces section (dynamic list with clip counts + drag-and-drop DropTarget per Space)
        let spaces_header = GtkBox::new(Orientation::Horizontal, 4);
        let sp_lbl = Label::new(Some("SPACES"));
        sp_lbl.set_xalign(0.0);
        sp_lbl.set_hexpand(true);
        sp_lbl.add_css_class("pf-section-label");
        let new_space_btn = Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New Space")
            .has_frame(false)
            .build();
        {
            let act = Rc::clone(&on_action);
            new_space_btn.connect_clicked(move |_| act(UiAction::NewSpace));
        }
        spaces_header.append(&sp_lbl);
        spaces_header.append(&new_space_btn);
        nav_scroll_inner.append(&spaces_header);

        let spaces_list = ListBox::new();
        spaces_list.set_selection_mode(gtk4::SelectionMode::Single);
        spaces_list.add_css_class("navigation-sidebar");
        let spaces_ids: Rc<RefCell<Vec<i64>>> = Rc::new(RefCell::new(Vec::new()));
        nav_scroll_inner.append(&spaces_list);

        if let Some(first) = nav_list.row_at_index(0) {
            nav_list.select_row(Some(&first));
        }

        let nav_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vexpand(true)
            .hexpand(false)
            .min_content_width(220)
            .max_content_width(220)
            .propagate_natural_width(false)
            .child(&nav_scroll_inner)
            .build();
        sidebar_box.append(&nav_scroll);

        root_hbox.append(&sidebar_box);
        root_hbox.append(&Separator::new(Orientation::Vertical));

        // --- Right main content pane ---
        let content_vbox = GtkBox::new(Orientation::Vertical, 0);
        content_vbox.set_hexpand(true);
        content_vbox.set_vexpand(true);

        // Toolbar: Search + Pause + Clear
        let toolbar = GtkBox::new(Orientation::Horizontal, 8);
        toolbar.add_css_class("pf-toolbar");

        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search Clipboard… (Ctrl+F)"));
        search_entry.add_css_class("pf-search");
        search_entry.set_hexpand(true);
        toolbar.append(&search_entry);

        let pause_btn = ToggleButton::builder()
            .icon_name("media-playback-pause-symbolic")
            .tooltip_text("Pause clipboard capture")
            .active(initial_paused)
            .build();
        toolbar.append(&pause_btn);

        let select_btn = ToggleButton::builder()
            .icon_name("object-select-symbolic")
            .tooltip_text("Select multiple clips (Ctrl+Click / Shift+Click / Ctrl+A)")
            .build();
        toolbar.append(&select_btn);

        let clear_btn = Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text("Clear unpinned history")
            .build();
        toolbar.append(&clear_btn);

        let shortcuts_btn = Button::builder()
            .icon_name("preferences-desktop-keyboard-shortcuts-symbolic")
            .tooltip_text("Global shortcuts")
            .build();
        toolbar.append(&shortcuts_btn);

        let settings_btn = Button::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text("Settings")
            .build();
        toolbar.append(&settings_btn);

        let theme_btn = Button::builder()
            .icon_name("weather-clear-night-symbolic")
            .tooltip_text("Toggle Dark / Light theme")
            .build();
        toolbar.append(&theme_btn);

        let detail_toggle_btn = ToggleButton::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text("Toggle detail panel (F9)")
            .active(true)
            .build();
        toolbar.append(&detail_toggle_btn);

        content_vbox.append(&toolbar);

        let paused_banner = Label::new(Some("Clipboard capture is paused"));
        paused_banner.add_css_class("pf-paused-banner");
        paused_banner.set_visible(initial_paused);
        content_vbox.append(&paused_banner);

        // Contextual bulk action bar (shown when Select mode is ON or ≥ 2 clips are selected)
        let bulk_bar = GtkBox::new(Orientation::Horizontal, 6);
        bulk_bar.add_css_class("pf-bulk-bar");
        bulk_bar.set_visible(false);

        let bulk_count_lbl = Label::new(Some("Select clips…"));
        bulk_count_lbl.add_css_class("pf-bulk-count");
        bulk_count_lbl.set_xalign(0.0);
        bulk_count_lbl.set_hexpand(true);
        bulk_bar.append(&bulk_count_lbl);

        let bulk_select_all_btn = Button::builder()
            .label("Select All")
            .tooltip_text("Select all visible clips (Ctrl+A)")
            .focus_on_click(false)
            .build();
        bulk_select_all_btn.add_css_class("pf-bulk-btn");
        bulk_bar.append(&bulk_select_all_btn);

        let bulk_pin_btn = Button::builder()
            .icon_name("starred-symbolic")
            .tooltip_text("Pin / Unpin selected (Ctrl+P)")
            .focus_on_click(false)
            .sensitive(false)
            .build();
        bulk_pin_btn.add_css_class("pf-bulk-btn");
        bulk_bar.append(&bulk_pin_btn);

        let bulk_move_btn = Button::builder()
            .icon_name("folder-symbolic")
            .tooltip_text("Move selected to Space (Ctrl+M)")
            .focus_on_click(false)
            .sensitive(false)
            .build();
        bulk_move_btn.add_css_class("pf-bulk-btn");
        bulk_bar.append(&bulk_move_btn);

        let bulk_queue_btn = Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add selected to Paste Queue (Ctrl+Q)")
            .focus_on_click(false)
            .sensitive(false)
            .build();
        bulk_queue_btn.add_css_class("pf-bulk-btn");
        bulk_bar.append(&bulk_queue_btn);

        let bulk_copy_btn = Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text("Copy selected clips combined")
            .focus_on_click(false)
            .sensitive(false)
            .build();
        bulk_copy_btn.add_css_class("pf-bulk-btn");
        bulk_bar.append(&bulk_copy_btn);

        let bulk_del_btn = Button::builder()
            .icon_name("user-trash-symbolic")
            .label("Delete")
            .tooltip_text("Delete selected clips (Del)")
            .focus_on_click(false)
            .sensitive(false)
            .build();
        bulk_del_btn.add_css_class("pf-bulk-btn");
        bulk_del_btn.add_css_class("pf-bulk-delete");
        bulk_bar.append(&bulk_del_btn);

        let bulk_clear_btn = Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Clear selection (Esc)")
            .has_frame(false)
            .focus_on_click(false)
            .build();
        bulk_bar.append(&bulk_clear_btn);

        content_vbox.append(&bulk_bar);
        content_vbox.append(&Separator::new(Orientation::Horizontal));

        // Clip ListView (recycled rows with native MultiSelection + optional checkboxes)
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = MultiSelection::new(Some(model.clone()));
        let factory = build_row_factory(
            thumbs_dir,
            selection.clone(),
            select_btn.clone(),
            Rc::clone(&on_action),
        );
        let list_view = ListView::new(Some(selection.clone()), Some(factory));
        list_view.add_css_class("pf-card-list");
        list_view.set_single_click_activate(false);

        // Double-click / Enter on a row copies it back to CLIPBOARD
        {
            let sel_clone = selection.clone();
            let act_clone = Rc::clone(&on_action);
            list_view.connect_activate(move |_lv, pos| {
                if let Some(obj) = sel_clone.item(pos)
                    && let Ok(boxed) = obj.downcast::<glib::BoxedAnyObject>()
                {
                    let id = boxed.borrow::<ClipRecord>().id;
                    act_clone(UiAction::CopyClip(id));
                }
            });
        }

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&list_view)
            .build();

        let empty_label = Label::new(Some("No clips yet. Copy something to see it here."));
        empty_label.add_css_class("pf-empty-state");
        empty_label.set_valign(Align::Center);
        empty_label.set_halign(Align::Center);

        let stack = Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        stack.set_hhomogeneous(true);
        stack.add_named(&scrolled, Some("list"));
        stack.add_named(&empty_label, Some("empty"));

        // Collapsible right-hand Detail Panel (`GtkPaned`, F9 toggle)
        let on_detail_action: Rc<dyn Fn(DetailAction)> = {
            let act = Rc::clone(&on_action);
            Rc::new(move |da| match da {
                DetailAction::CopyText(t) => act(UiAction::CopyText(t)),
                DetailAction::CopyClip(id) => act(UiAction::CopyClip(id)),
                DetailAction::SaveImageToDownloads(id) => act(UiAction::SaveImageToDownloads(id)),
                DetailAction::OpenImageInViewer(id) => act(UiAction::OpenImageInViewer(id)),
                DetailAction::OpenUrl(u) => act(UiAction::OpenUrl(u)),
                DetailAction::SetLanguage { clip_id, lang } => {
                    act(UiAction::SetLanguage { clip_id, lang })
                }
                DetailAction::SetExpiry { clip_id, secs } => {
                    act(UiAction::SetExpiry { clip_id, secs })
                }
            })
        };
        let detail_panel = Rc::new(DetailPanel::new(Rc::clone(&store), on_detail_action));

        let paned = Paned::new(Orientation::Horizontal);
        paned.set_vexpand(true);
        paned.set_hexpand(true);
        paned.set_start_child(Some(&stack));
        paned.set_end_child(Some(detail_panel.widget()));
        paned.set_resize_start_child(true);
        paned.set_resize_end_child(false);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        paned.set_position(460);
        let on_queue_action: Rc<dyn Fn(QueueUiAction)> = {
            let act = Rc::clone(&on_action);
            Rc::new(move |qa| act(UiAction::Queue(qa)))
        };
        let queue_view = Rc::new(QueueView::new(Rc::clone(&store), on_queue_action));

        let main_stack = Stack::new();
        main_stack.set_vexpand(true);
        main_stack.set_hexpand(true);
        main_stack.add_named(&paned, Some("clips"));
        main_stack.add_named(queue_view.widget(), Some("queue"));
        content_vbox.append(&main_stack);

        // Update detail panel and bulk action bar whenever selection changes
        let sync_bulk_bar: Rc<dyn Fn()> = {
            let sel_c = selection.clone();
            let sb_c = select_btn.clone();
            let bar_c = bulk_bar.clone();
            let lbl_c = bulk_count_lbl.clone();
            let del_c = bulk_del_btn.clone();
            let pin_c = bulk_pin_btn.clone();
            let move_c = bulk_move_btn.clone();
            let queue_c = bulk_queue_btn.clone();
            let copy_c = bulk_copy_btn.clone();
            Rc::new(move || {
                let count = sel_c.selection().size();
                let show = sb_c.is_active() || count > 1;
                bar_c.set_visible(show);
                if count == 0 {
                    lbl_c.set_text("Select clips…");
                } else {
                    lbl_c.set_text(&format!("{count} selected"));
                }
                let has_any = count > 0;
                del_c.set_sensitive(has_any);
                pin_c.set_sensitive(has_any);
                move_c.set_sensitive(has_any);
                queue_c.set_sensitive(has_any);
                copy_c.set_sensitive(has_any);
            })
        };

        {
            let dp = Rc::clone(&detail_panel);
            let sync_bar = Rc::clone(&sync_bulk_bar);
            selection.connect_selection_changed(move |sel, _pos, _n| {
                sync_bar();
                let positions = super::bitset_positions(&sel.selection());
                if let Some(&first_pos) = positions.first()
                    && let Some(obj) = sel.item(first_pos)
                    && let Ok(boxed) = obj.downcast::<glib::BoxedAnyObject>()
                {
                    dp.show_clip(&boxed.borrow::<ClipRecord>());
                } else {
                    dp.clear();
                }
            });
        }

        // Wire Select mode toggle & bulk action bar buttons
        {
            let sel_c = selection.clone();
            let sync_bar = Rc::clone(&sync_bulk_bar);
            select_btn.connect_toggled(move |btn| {
                if btn.is_active() && sel_c.selection().size() <= 1 {
                    sel_c.unselect_all();
                }
                sync_bar();
            });
        }
        {
            let sel_c = selection.clone();
            bulk_select_all_btn.connect_clicked(move |_| {
                sel_c.select_all();
            });
        }
        {
            let sel_c = selection.clone();
            let sb_c = select_btn.clone();
            bulk_clear_btn.connect_clicked(move |_| {
                sel_c.unselect_all();
                sb_c.set_active(false);
            });
        }
        {
            let sel_c = selection.clone();
            let act_c = Rc::clone(&on_action);
            bulk_del_btn.connect_clicked(move |_| {
                let ids = selected_clip_ids(&sel_c);
                if !ids.is_empty() {
                    act_c(UiAction::DeleteClips(ids));
                }
            });
        }
        {
            let sel_c = selection.clone();
            let act_c = Rc::clone(&on_action);
            bulk_pin_btn.connect_clicked(move |_| {
                let ids = selected_clip_ids(&sel_c);
                if !ids.is_empty() {
                    act_c(UiAction::TogglePinClips(ids));
                }
            });
        }
        {
            let sel_c = selection.clone();
            let act_c = Rc::clone(&on_action);
            bulk_move_btn.connect_clicked(move |_| {
                let ids = selected_clip_ids(&sel_c);
                if !ids.is_empty() {
                    act_c(UiAction::PromptMoveClips(ids));
                }
            });
        }
        {
            let sel_c = selection.clone();
            let act_c = Rc::clone(&on_action);
            bulk_queue_btn.connect_clicked(move |_| {
                let ids = selected_clip_ids(&sel_c);
                if !ids.is_empty() {
                    act_c(UiAction::AddClipsToQueue(ids));
                }
            });
        }
        {
            let sel_c = selection.clone();
            let act_c = Rc::clone(&on_action);
            bulk_copy_btn.connect_clicked(move |_| {
                let ids = selected_clip_ids(&sel_c);
                if !ids.is_empty() {
                    act_c(UiAction::CopyClipsCombined(ids));
                }
            });
        }

        // Toggle detail panel visibility from toolbar button
        {
            let dp = Rc::clone(&detail_panel);
            detail_toggle_btn.connect_toggled(move |btn| {
                dp.widget().set_visible(btn.is_active());
            });
        }

        // Bottom status bar
        let status_label = Label::new(Some("0 clips"));
        status_label.set_xalign(0.0);
        status_label.add_css_class("pf-status-bar");
        content_vbox.append(&status_label);

        root_hbox.append(&content_vbox);
        window.set_child(Some(&root_hbox));

        let nav_state = Rc::new(RefCell::new(NavSelection::default()));
        let reloading_spaces = Rc::new(Cell::new(false));

        let main_win = Self {
            window,
            model,
            selection,
            list_view,
            scrolled,
            search_entry,
            select_btn,
            stack,
            queue_view,
            queue_badge,
            spaces_list: spaces_list.clone(),
            spaces_ids: Rc::clone(&spaces_ids),
            reloading_spaces: Rc::clone(&reloading_spaces),
            paused_banner,
            pause_btn,
            theme_btn: theme_btn.clone(),
            status_label,
            nav_state,
            store,
            ephemeral,
            on_action: Rc::clone(&on_action),
        };

        // Wire toolbar signals
        {
            let act = Rc::clone(&on_action);
            main_win.pause_btn.connect_toggled(move |_| {
                act(UiAction::TogglePause);
            });
        }
        {
            let act = Rc::clone(&on_action);
            clear_btn.connect_clicked(move |_| {
                act(UiAction::ClearUnpinned);
            });
        }
        {
            let act = Rc::clone(&on_action);
            shortcuts_btn.connect_clicked(move |_| {
                act(UiAction::OpenShortcuts);
            });
        }
        {
            let act = Rc::clone(&on_action);
            settings_btn.connect_clicked(move |_| {
                act(UiAction::OpenSettings);
            });
        }
        {
            let act = Rc::clone(&on_action);
            theme_btn.connect_clicked(move |_| {
                act(UiAction::ToggleDarkTheme);
            });
        }

        // Wire search live refresh
        {
            let model_c = main_win.model.clone();
            let sel_c = main_win.selection.clone();
            let lv_c = main_win.list_view.clone();
            let scroll_c = main_win.scrolled.clone();
            let stack_c = main_win.stack.clone();
            let status_c = main_win.status_label.clone();
            let sb_c = main_win.select_btn.clone();
            let nav_c = Rc::clone(&main_win.nav_state);
            let store_c = Rc::clone(&main_win.store);
            let eph_c = Rc::clone(&main_win.ephemeral);
            main_win.search_entry.connect_search_changed(move |entry| {
                reload_list(
                    &store_c.borrow(),
                    &eph_c.borrow(),
                    &model_c,
                    &sel_c,
                    &lv_c,
                    &scroll_c,
                    &stack_c,
                    &status_c,
                    &nav_c.borrow(),
                    entry.text().as_str(),
                    true,
                    sb_c.is_active(),
                );
            });
        }

        // Wire sidebar selection
        {
            let model_c = main_win.model.clone();
            let sel_c = main_win.selection.clone();
            let lv_c = main_win.list_view.clone();
            let scroll_c = main_win.scrolled.clone();
            let stack_c = main_win.stack.clone();
            let status_c = main_win.status_label.clone();
            let sb_c = main_win.select_btn.clone();
            let nav_c = Rc::clone(&main_win.nav_state);
            let store_c = Rc::clone(&main_win.store);
            let eph_c = Rc::clone(&main_win.ephemeral);
            let search_c = main_win.search_entry.clone();
            let qv_c = Rc::clone(&main_win.queue_view);
            let mstack_c = main_stack.clone();
            let sp_list_c = spaces_list.clone();
            let targets = Rc::new(nav_targets);
            nav_list.connect_row_selected(move |_lb, row_opt| {
                let Some(row) = row_opt else { return };
                let idx = row.index();
                if idx < 0 {
                    return;
                }
                sp_list_c.unselect_all();
                if let Some(target) = targets.get(idx as usize) {
                    *nav_c.borrow_mut() = target.clone();
                    if target.show_queue {
                        qv_c.refresh();
                        mstack_c.set_visible_child_name("queue");
                    } else {
                        mstack_c.set_visible_child_name("clips");
                        reload_list(
                            &store_c.borrow(),
                            &eph_c.borrow(),
                            &model_c,
                            &sel_c,
                            &lv_c,
                            &scroll_c,
                            &stack_c,
                            &status_c,
                            &nav_c.borrow(),
                            search_c.text().as_str(),
                            true,
                            sb_c.is_active(),
                        );
                    }
                }
            });
        }

        // Wire Spaces sidebar selection
        {
            let model_c = main_win.model.clone();
            let sel_c = main_win.selection.clone();
            let lv_c = main_win.list_view.clone();
            let scroll_c = main_win.scrolled.clone();
            let stack_c = main_win.stack.clone();
            let status_c = main_win.status_label.clone();
            let sb_c = main_win.select_btn.clone();
            let nav_c = Rc::clone(&main_win.nav_state);
            let store_c = Rc::clone(&main_win.store);
            let eph_c = Rc::clone(&main_win.ephemeral);
            let search_c = main_win.search_entry.clone();
            let mstack_c = main_stack.clone();
            let nav_list_c = nav_list.clone();
            let sp_ids_c = Rc::clone(&spaces_ids);
            let reloading_c = Rc::clone(&reloading_spaces);
            spaces_list.connect_row_selected(move |_lb, row_opt| {
                if reloading_c.get() {
                    return;
                }
                let Some(row) = row_opt else { return };
                let idx = row.index();
                if idx < 0 {
                    return;
                }
                nav_list_c.unselect_all();
                if let Some(&space_id) = sp_ids_c.borrow().get(idx as usize) {
                    *nav_c.borrow_mut() = NavSelection {
                        space_id: Some(space_id),
                        ..Default::default()
                    };
                    mstack_c.set_visible_child_name("clips");
                    reload_list(
                        &store_c.borrow(),
                        &eph_c.borrow(),
                        &model_c,
                        &sel_c,
                        &lv_c,
                        &scroll_c,
                        &stack_c,
                        &status_c,
                        &nav_c.borrow(),
                        search_c.text().as_str(),
                        true,
                        sb_c.is_active(),
                    );
                }
            });
        }

        // Wire window keyboard shortcuts (Ctrl+F, Ctrl+A, Esc, Delete, Ctrl+P/Q/M, F2, Enter)
        {
            let key_ctrl = EventControllerKey::new();
            let search_c = main_win.search_entry.clone();
            let sel_c = main_win.selection.clone();
            let sb_c = main_win.select_btn.clone();
            let win_weak = main_win.window.downgrade();
            let act_c = Rc::clone(&on_action);
            let dt_btn = detail_toggle_btn.clone();

            key_ctrl.connect_key_pressed(move |_ctrl, key, _code, mods| {
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
                if key == gdk::Key::F9 {
                    dt_btn.set_active(!dt_btn.is_active());
                    return glib::Propagation::Stop;
                }
                if ctrl && shift && (key == gdk::Key::u || key == gdk::Key::U) {
                    act_c(UiAction::ToggleUniversalPasteShortcut);
                    return glib::Propagation::Stop;
                }
                if ctrl && (key == gdk::Key::f || key == gdk::Key::F) {
                    search_c.grab_focus();
                    return glib::Propagation::Stop;
                }
                if ctrl && (key == gdk::Key::a || key == gdk::Key::A) && !search_c.has_focus() {
                    sel_c.select_all();
                    return glib::Propagation::Stop;
                }
                if key == gdk::Key::Escape {
                    if !search_c.text().is_empty() {
                        search_c.set_text("");
                    } else if sb_c.is_active() || sel_c.selection().size() > 1 {
                        sel_c.unselect_all();
                        sb_c.set_active(false);
                    } else if let Some(w) = win_weak.upgrade() {
                        w.set_visible(false);
                    }
                    return glib::Propagation::Stop;
                }
                let ids = selected_clip_ids(&sel_c);
                if !ids.is_empty() {
                    if ctrl && (key == gdk::Key::p || key == gdk::Key::P) {
                        if ids.len() == 1 {
                            act_c(UiAction::TogglePin(ids[0]));
                        } else {
                            act_c(UiAction::TogglePinClips(ids));
                        }
                        return glib::Propagation::Stop;
                    }
                    if ctrl && (key == gdk::Key::q || key == gdk::Key::Q) {
                        if ids.len() == 1 {
                            act_c(UiAction::AddToQueue(ids[0]));
                        } else {
                            act_c(UiAction::AddClipsToQueue(ids));
                        }
                        return glib::Propagation::Stop;
                    }
                    if ctrl && (key == gdk::Key::m || key == gdk::Key::M) {
                        if ids.len() == 1 {
                            act_c(UiAction::PromptMoveClip(ids[0]));
                        } else {
                            act_c(UiAction::PromptMoveClips(ids));
                        }
                        return glib::Propagation::Stop;
                    }
                    if key == gdk::Key::F2 && ids.len() == 1 {
                        act_c(UiAction::PromptRenameClip(ids[0]));
                        return glib::Propagation::Stop;
                    }
                    if key == gdk::Key::Delete && !search_c.has_focus() {
                        if ids.len() == 1 {
                            act_c(UiAction::DeleteClip(ids[0]));
                        } else {
                            act_c(UiAction::DeleteClips(ids));
                        }
                        return glib::Propagation::Stop;
                    }
                    if (key == gdk::Key::Return || key == gdk::Key::KP_Enter)
                        && !search_c.has_focus()
                    {
                        if ids.len() == 1 {
                            act_c(UiAction::CopyClip(ids[0]));
                        } else {
                            act_c(UiAction::CopyClipsCombined(ids));
                        }
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            main_win.window.add_controller(key_ctrl);
        }

        main_win.refresh();
        main_win
    }

    pub fn window(&self) -> &ApplicationWindow {
        &self.window
    }

    pub fn present(&self) {
        self.refresh();
        self.window.present();
    }

    pub fn toggle(&self) {
        if self.window.is_visible() {
            self.window.set_visible(false);
        } else {
            self.present();
        }
    }

    pub fn set_dark_theme(&self, dark: bool) {
        if dark {
            self.window.add_css_class("pf-dark");
            self.theme_btn.set_icon_name("weather-clear-symbolic");
            self.theme_btn.set_tooltip_text(Some("Switch to Light theme"));
        } else {
            self.window.remove_css_class("pf-dark");
            self.theme_btn.set_icon_name("weather-clear-night-symbolic");
            self.theme_btn.set_tooltip_text(Some("Switch to Dark theme"));
        }
    }

    pub fn set_compact_density(&self, compact: bool) {
        if compact {
            self.window.add_css_class("pf-compact");
        } else {
            self.window.remove_css_class("pf-compact");
        }
    }

    pub fn set_paused_ui(&self, paused: bool) {
        self.paused_banner.set_visible(paused);
        if self.pause_btn.is_active() != paused {
            self.pause_btn.set_active(paused);
        }
    }

    pub fn sync_queue_state(&self, universal: bool, manual: bool, count: usize) {
        self.queue_badge.set_text(&count.to_string());
        self.queue_view.sync_switches(universal, manual);
        self.queue_view.refresh();
    }

    pub fn refresh(&self) {
        let qcount = self.store.borrow().queue_count().unwrap_or(0);
        self.queue_badge.set_text(&qcount.to_string());
        self.queue_view.refresh();
        self.reload_spaces_sidebar();
        reload_list(
            &self.store.borrow(),
            &self.ephemeral.borrow(),
            &self.model,
            &self.selection,
            &self.list_view,
            &self.scrolled,
            &self.stack,
            &self.status_label,
            &self.nav_state.borrow(),
            self.search_entry.text().as_str(),
            false,
            self.select_btn.is_active(),
        );
    }

    fn reload_spaces_sidebar(&self) {
        self.reloading_spaces.set(true);
        let selected_space = self.nav_state.borrow().space_id;
        while let Some(child) = self.spaces_list.first_child() {
            self.spaces_list.remove(&child);
        }
        let mut ids = self.spaces_ids.borrow_mut();
        ids.clear();

        let spaces = self
            .store
            .borrow()
            .list_spaces_with_counts()
            .unwrap_or_default();

        for (sp, count) in spaces {
            ids.push(sp.id);
            let h = GtkBox::new(Orientation::Horizontal, 6);
            h.set_margin_top(4);
            h.set_margin_bottom(4);
            h.set_margin_start(6);
            h.set_margin_end(4);

            let img = Image::from_icon_name(&sp.icon);
            let lbl = Label::new(Some(&sp.name));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            lbl.set_ellipsize(pango::EllipsizeMode::End);

            let cnt = Label::new(Some(&count.to_string()));
            cnt.add_css_class("pf-clip-meta");

            let edit_btn = Button::builder()
                .icon_name("document-edit-symbolic")
                .tooltip_text("Edit Space")
                .has_frame(false)
                .build();
            {
                let sid = sp.id;
                let act = Rc::clone(&self.on_action);
                edit_btn.connect_clicked(move |_| act(UiAction::EditSpace(sid)));
            }

            h.append(&img);
            h.append(&lbl);
            h.append(&cnt);
            h.append(&edit_btn);

            let row = ListBoxRow::new();
            row.set_child(Some(&h));

            // GTK4 DropTarget: dropping a clip ID onto a Space row moves the clip to that Space
            let drop_target = DropTarget::new(i64::static_type(), gdk::DragAction::MOVE);
            {
                let target_space_id = sp.id;
                let act = Rc::clone(&self.on_action);
                drop_target.connect_drop(move |_dt, val, _x, _y| {
                    if let Ok(clip_id) = val.get::<i64>() {
                        act(UiAction::MoveClipToSpace {
                            clip_id,
                            space_id: target_space_id,
                        });
                        return true;
                    }
                    false
                });
            }
            row.add_controller(drop_target);

            self.spaces_list.append(&row);
            if selected_space == Some(sp.id) {
                self.spaces_list.select_row(Some(&row));
            }
        }
        self.reloading_spaces.set(false);
    }
}

fn selected_clip_ids(selection: &MultiSelection) -> Vec<i64> {
    super::bitset_positions(&selection.selection())
        .into_iter()
        .filter_map(|pos| {
            selection
                .item(pos)
                .and_downcast::<glib::BoxedAnyObject>()
                .map(|b| b.borrow::<ClipRecord>().id)
        })
        .collect()
}

fn reload_list(
    store: &Store,
    ephemeral: &EphemeralStore,
    model: &gio::ListStore,
    selection: &MultiSelection,
    list_view: &ListView,
    scrolled: &ScrolledWindow,
    stack: &Stack,
    status_label: &Label,
    nav: &NavSelection,
    query: &str,
    reset_view: bool,
    keep_empty_selection: bool,
) {
    let filter = ClipFilter {
        query: if query.trim().is_empty() {
            None
        } else {
            Some(query.to_string())
        },
        kind: nav.kind,
        kinds: nav.kinds.clone(),
        space_id: nav.space_id,
        pinned_only: nav.pinned_only,
        limit: 200,
        offset: 0,
    };

    let persistent = store.list_clips(&filter).unwrap_or_default();
    let eph = if !nav.pinned_only
        && nav.space_id.is_none()
        && nav.kind.is_none()
        && nav.kinds.is_empty()
        && query.trim().is_empty()
    {
        ephemeral.list()
    } else {
        Vec::new()
    };
    let clips = super::merge_and_sort_clips(persistent, eph);
    let count = clips.len();
    super::sync_clip_multi_list_view(
        model,
        selection,
        list_view,
        scrolled,
        clips,
        reset_view,
        keep_empty_selection,
    );

    if count == 0 {
        stack.set_visible_child_name("empty");
    } else {
        stack.set_visible_child_name("list");
    }
    status_label.set_text(&format!(
        "{count} clip{}",
        if count == 1 { "" } else { "s" }
    ));
}

struct RowWidgets {
    card: GtkBox,
    clip_id: Rc<Cell<i64>>,
    check_btn: CheckButton,
    syncing_check: Rc<Cell<bool>>,
    thumb: Image,
    swatch: DrawingArea,
    swatch_rgba: Rc<Cell<(f64, f64, f64, f64)>>,
    chip_icon: Image,
    kind_badge: Label,
    preview: Label,
    meta: Label,
    pin_btn: Button,
}

fn build_row_factory(
    thumbs_dir: PathBuf,
    selection: MultiSelection,
    select_btn: ToggleButton,
    on_action: Rc<dyn Fn(UiAction)>,
) -> SignalListItemFactory {
    let factory = SignalListItemFactory::new();

    {
        let on_action_setup = Rc::clone(&on_action);
        let sel_setup = selection.clone();
        let sb_setup = select_btn.clone();
        factory.connect_setup(move |_f, obj| {
            let Some(item) = obj.downcast_ref::<ListItem>() else {
                return;
            };

            let row_box = GtkBox::new(Orientation::Horizontal, 10);
            row_box.add_css_class("pf-clip-row");

            let check_btn = CheckButton::builder()
                .valign(Align::Center)
                .focus_on_click(false)
                .can_focus(false)
                .build();
            check_btn.add_css_class("pf-row-check");
            sb_setup
                .bind_property("active", &check_btn, "visible")
                .sync_create()
                .build();

            let syncing_check = Rc::new(Cell::new(false));
            {
                let item_weak = item.downgrade();
                let sel_c = sel_setup.clone();
                let sync_c = Rc::clone(&syncing_check);
                check_btn.connect_toggled(move |cb| {
                    if sync_c.get() {
                        return;
                    }
                    if let Some(li) = item_weak.upgrade() {
                        let pos = li.position();
                        if pos != gtk4::INVALID_LIST_POSITION {
                            if cb.is_active() {
                                sel_c.select_item(pos, false);
                            } else {
                                sel_c.unselect_item(pos);
                            }
                        }
                    }
                });
            }
            {
                let cb_c = check_btn.clone();
                let sync_c = Rc::clone(&syncing_check);
                item.connect_selected_notify(move |li| {
                    sync_c.set(true);
                    cb_c.set_active(li.is_selected());
                    sync_c.set(false);
                });
            }
            row_box.append(&check_btn);

            let thumb = Image::new();
            thumb.set_pixel_size(44);
            thumb.set_valign(Align::Center);
            thumb.add_css_class("pf-thumb-frame");
            thumb.set_visible(false);
            row_box.append(&thumb);

            let text_col = GtkBox::new(Orientation::Vertical, 6);
            text_col.set_hexpand(true);

            let top_line = GtkBox::new(Orientation::Horizontal, 8);
            let swatch_rgba = Rc::new(Cell::new((0.5, 0.5, 0.5, 1.0)));
            let swatch = DrawingArea::new();
            swatch.set_content_width(18);
            swatch.set_content_height(18);
            swatch.set_valign(Align::Center);
            swatch.add_css_class("pf-color-swatch");
            swatch.set_visible(false);
            {
                let rgba_c = Rc::clone(&swatch_rgba);
                swatch.set_draw_func(move |_a, cr, w, h| {
                    let (r, g, b, a) = rgba_c.get();
                    cr.set_source_rgba(r, g, b, a);
                    cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
                    let _ = cr.fill();
                });
            }
            top_line.append(&swatch);

            let preview = Label::new(None);
            preview.set_xalign(0.0);
            preview.set_lines(2);
            preview.set_single_line_mode(false);
            preview.set_ellipsize(pango::EllipsizeMode::End);
            preview.set_wrap(true);
            preview.set_wrap_mode(pango::WrapMode::WordChar);
            preview.add_css_class("pf-clip-preview");
            preview.set_hexpand(true);
            top_line.append(&preview);
            text_col.append(&top_line);

            let meta_row = GtkBox::new(Orientation::Horizontal, 6);
            let chip_box = GtkBox::new(Orientation::Horizontal, 0);
            chip_box.add_css_class("pf-icon-chip");
            let chip_icon = Image::new();
            chip_icon.set_pixel_size(13);
            chip_box.append(&chip_icon);
            meta_row.append(&chip_box);

            let kind_badge = Label::new(None);
            kind_badge.add_css_class("pf-kind-badge");
            meta_row.append(&kind_badge);

            let meta = Label::new(None);
            meta.set_xalign(0.0);
            meta.add_css_class("pf-clip-meta");
            meta_row.append(&meta);
            text_col.append(&meta_row);

            row_box.append(&text_col);

            // Row action buttons (connected once per recycled widget)
            let clip_id = Rc::new(Cell::new(0i64));

            let pin_btn = Button::builder()
                .icon_name("non-starred-symbolic")
                .tooltip_text("Pin / Unpin (Ctrl+P)")
                .has_frame(false)
                .focus_on_click(false)
                .can_focus(false)
                .valign(Align::Center)
                .build();
            pin_btn.add_css_class("pf-row-action");
            {
                let id_c = Rc::clone(&clip_id);
                let act = Rc::clone(&on_action_setup);
                pin_btn.connect_clicked(move |_| {
                    let id = id_c.get();
                    if id > 0 {
                        act(UiAction::TogglePin(id));
                    }
                });
            }

            let copy_btn = Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text("Copy to clipboard (Enter)")
                .has_frame(false)
                .focus_on_click(false)
                .can_focus(false)
                .valign(Align::Center)
                .build();
            copy_btn.add_css_class("pf-row-action");
            {
                let id_c = Rc::clone(&clip_id);
                let act = Rc::clone(&on_action_setup);
                copy_btn.connect_clicked(move |_| {
                    let id = id_c.get();
                    if id != 0 {
                        act(UiAction::CopyClip(id));
                    }
                });
            }

            let del_btn = Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Delete clip (Del)")
                .has_frame(false)
                .focus_on_click(false)
                .can_focus(false)
                .valign(Align::Center)
                .build();
            del_btn.add_css_class("pf-row-action");
            {
                let id_c = Rc::clone(&clip_id);
                let act = Rc::clone(&on_action_setup);
                del_btn.connect_clicked(move |_| {
                    let id = id_c.get();
                    if id != 0 {
                        act(UiAction::DeleteClip(id));
                    }
                });
            }

            let queue_btn = Button::builder()
                .icon_name("list-add-symbolic")
                .tooltip_text("Add to Paste Queue (Ctrl+Q)")
                .has_frame(false)
                .focus_on_click(false)
                .can_focus(false)
                .valign(Align::Center)
                .build();
            queue_btn.add_css_class("pf-row-action");
            {
                let id_c = Rc::clone(&clip_id);
                let act = Rc::clone(&on_action_setup);
                queue_btn.connect_clicked(move |_| {
                    let id = id_c.get();
                    if id > 0 {
                        act(UiAction::AddToQueue(id));
                    }
                });
            }

            row_box.append(&pin_btn);
            row_box.append(&queue_btn);
            row_box.append(&copy_btn);
            row_box.append(&del_btn);

            // GTK4 DragSource: drag any clip row onto a sidebar Space to move it
            let drag_src = DragSource::new();
            drag_src.set_actions(gdk::DragAction::MOVE);
            {
                let id_c = Rc::clone(&clip_id);
                drag_src.connect_prepare(move |_src, _x, _y| {
                    let id = id_c.get();
                    if id > 0 {
                        Some(gdk::ContentProvider::for_value(&id.to_value()))
                    } else {
                        None
                    }
                });
            }
            row_box.add_controller(drag_src);

            let widgets = Rc::new(RowWidgets {
                card: row_box.clone(),
                clip_id,
                check_btn,
                syncing_check,
                thumb,
                swatch,
                swatch_rgba,
                chip_icon,
                kind_badge,
                preview,
                meta,
                pin_btn,
            });
            // SAFETY: Storing Rust struct in GObject qdata keyed uniquely on the row widget.
            unsafe {
                row_box.set_data("pf-row-widgets", widgets);
            }

            item.set_child(Some(&row_box));
        });
    }

    factory.connect_bind(move |_f, obj| {
        let Some(item) = obj.downcast_ref::<ListItem>() else {
            return;
        };
        let Some(boxed) = item
            .item()
            .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
        else {
            return;
        };
        let Some(child) = item.child() else {
            return;
        };
        let clip = boxed.borrow::<ClipRecord>();
        // SAFETY: Same key and type set in `connect_setup`.
        let widgets_opt: Option<Rc<RowWidgets>> = unsafe {
            child
                .data::<Rc<RowWidgets>>("pf-row-widgets")
                .map(|p| Rc::clone(p.as_ref()))
        };
        let Some(w) = widgets_opt else {
            return;
        };

        for cls in ALL_CARD_CLASSES {
            w.card.remove_css_class(cls);
        }
        w.card.add_css_class(card_css_class(clip.kind, clip.id < 0));

        w.clip_id.set(clip.id);
        w.syncing_check.set(true);
        w.check_btn.set_active(item.is_selected());
        w.syncing_check.set(false);
        w.chip_icon.set_icon_name(Some(kind_icon_name(clip.kind)));
        w.kind_badge.set_text(kind_display_name(clip.kind));
        if let Some(ref title) = clip.title {
            w.preview.set_text(&format!("{title}\n{}", clip.preview));
        } else {
            w.preview.set_text(&clip.preview);
        }

        let rel = format_relative_time(clip.last_used_at, now_unix_ms());
        let size = format_bytes(clip.byte_size);
        let mut meta_parts = vec![rel, size];
        if let Some(ref app) = clip.source_app {
            meta_parts.push(app.clone());
        }
        if clip.copy_count > 1 {
            meta_parts.push(format!("×{}", clip.copy_count));
        }
        if let Some(exp) = clip.expires_at {
            let rem_s = ((exp - now_unix_ms()).max(0) + 999) / 1000;
            if rem_s < 60 {
                meta_parts.push(format!("⏱ {rem_s}s"));
            } else if rem_s < 3600 {
                meta_parts.push(format!("⏱ {}m", rem_s / 60));
            } else {
                meta_parts.push(format!("⏱ {}h", rem_s / 3600));
            }
        }
        if clip.id < 0 {
            meta_parts.push("RAM-only".to_string());
        }
        w.meta.set_text(&meta_parts.join(" · "));

        if clip.pinned {
            w.pin_btn.set_icon_name("starred-symbolic");
            w.pin_btn.add_css_class("pf-pin-active");
        } else {
            w.pin_btn.set_icon_name("non-starred-symbolic");
            w.pin_btn.remove_css_class("pf-pin-active");
        }

        // Live color swatch for Color clips
        if clip.kind == ClipKind::Color
            && let Some(col) = pf_core::detect::color::parse_color(&clip.preview)
        {
            w.swatch_rgba.set((
                f64::from(col.r) / 255.0,
                f64::from(col.g) / 255.0,
                f64::from(col.b) / 255.0,
                f64::from(col.a) / 255.0,
            ));
            w.swatch.set_visible(true);
            w.swatch.queue_draw();
        } else {
            w.swatch.set_visible(false);
        }

        // Show thumbnail only for Image clips
        if clip.kind == ClipKind::Image
            && let Some(ref im) = clip.image
            && let Some(ref tkey) = im.thumb_key
        {
            let path = thumbs_dir.join(tkey);
            if path.exists() {
                w.thumb.set_from_file(Some(&path));
                w.thumb.set_visible(true);
                return;
            }
        }
        w.thumb.set_visible(false);
    });

    factory
}
