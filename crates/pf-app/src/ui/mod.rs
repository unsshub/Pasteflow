pub mod detail;
pub mod main_window;
pub mod overlay;
pub mod queue_view;
pub mod settings;
pub mod shortcut_dialog;
pub mod spaces_dialog;

use gtk4::CssProvider;
use gtk4::gdk::Display;
use gtk4::{
    Bitset, BitsetIter, ListScrollFlags, ListView, MultiSelection, ScrolledWindow, SingleSelection,
    gio, glib, prelude::*,
};
use pf_core::model::{ClipKind, ClipRecord};
use std::collections::HashSet;

/// Update a clip `ListStore` in place, applying the smallest mutation possible.
/// Replacing the whole model (`splice(0, n, ..)`) makes `ListView` throw away
/// every row and jump its scroll position back to the top, which is disruptive
/// when deleting or re-copying clips far down the list.
pub fn sync_clip_model(model: &gio::ListStore, clips: Vec<ClipRecord>) {
    let old_len = model.n_items() as usize;
    let same_at = |model_idx: usize, clip: &ClipRecord| -> bool {
        model
            .item(model_idx as u32)
            .and_downcast::<glib::BoxedAnyObject>()
            .is_some_and(|b| *b.borrow::<ClipRecord>() == *clip)
    };

    let max_common = old_len.min(clips.len());
    let mut prefix = 0;
    while prefix < max_common && same_at(prefix, &clips[prefix]) {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < max_common - prefix
        && same_at(old_len - 1 - suffix, &clips[clips.len() - 1 - suffix])
    {
        suffix += 1;
    }

    let remove_n = old_len - prefix - suffix;
    let new_end = clips.len() - suffix;
    if remove_n == 0 && new_end == prefix {
        return; // nothing changed
    }

    // Fast path for a single clip moving up (e.g., re-copying an older clip bumps it to the top)
    // or moving down (e.g., unpinning): remove + insert avoids recreating all intermediate rows.
    if old_len == clips.len() && remove_n >= 2 {
        let last = old_len - 1 - suffix;
        let moved_up = (prefix..last).all(|i| same_at(i, &clips[i + 1]));
        if moved_up {
            let moved_obj = glib::BoxedAnyObject::new(clips[prefix].clone());
            model.remove(last as u32);
            model.insert(prefix as u32, &moved_obj);
            return;
        }
        let moved_down = (prefix..last).all(|i| same_at(i + 1, &clips[i]));
        if moved_down {
            let moved_obj = glib::BoxedAnyObject::new(clips[last].clone());
            model.remove(prefix as u32);
            model.insert(last as u32, &moved_obj);
            return;
        }
    }

    let objects: Vec<glib::BoxedAnyObject> = clips
        .into_iter()
        .take(new_end)
        .skip(prefix)
        .map(glib::BoxedAnyObject::new)
        .collect();
    model.splice(prefix as u32, remove_n as u32, &objects);
}

/// Sync `model` with `clips` while either resetting scroll/selection to the top
/// (`reset_view = true`, e.g. tab/filter/search change) or preserving the user's
/// current scroll position and nearby selection (`reset_view = false`, e.g. delete,
/// pin, copy, or background capture).
pub fn sync_clip_list_view(
    model: &gio::ListStore,
    selection: &SingleSelection,
    list_view: &ListView,
    scrolled: &ScrolledWindow,
    clips: Vec<ClipRecord>,
    reset_view: bool,
) {
    let vadj = scrolled.vadjustment();
    let saved_scroll = vadj.value();
    let old_upper = vadj.upper();
    let old_page = vadj.page_size();
    let old_len = model.n_items();
    let prev_selected = selection.selected();
    let prev_selected_id = selection
        .selected_item()
        .and_downcast::<glib::BoxedAnyObject>()
        .map(|b| b.borrow::<ClipRecord>().id);
    let list_had_focus = list_view.has_focus() || list_view.focus_child().is_some();

    // Disable GTK4's `autoselect` during mutation: otherwise `GtkSingleSelection`
    // immediately resets `selected` to `0` when the selected item is removed,
    // which causes `ListView` to jump its scroll position back to the top.
    let was_autoselect = selection.is_autoselect();
    if !reset_view {
        selection.set_autoselect(false);
    }

    sync_clip_model(model, clips);

    let n = model.n_items();
    if reset_view {
        if n > 0 {
            selection.set_selected(0);
        }
        vadj.set_value(0.0);
        return;
    }

    let mut selected_was_deleted = false;
    let target_selected = if n == 0 {
        gtk4::INVALID_LIST_POSITION
    } else if let Some(prev_id) = prev_selected_id {
        let found = (0..n).find(|&i| {
            model
                .item(i)
                .and_downcast::<glib::BoxedAnyObject>()
                .is_some_and(|b| b.borrow::<ClipRecord>().id == prev_id)
        });
        if let Some(new_idx) = found {
            new_idx
        } else {
            selected_was_deleted = true;
            if prev_selected == gtk4::INVALID_LIST_POSITION {
                n - 1
            } else {
                prev_selected.min(n - 1)
            }
        }
    } else if prev_selected != gtk4::INVALID_LIST_POSITION {
        prev_selected.min(n - 1)
    } else {
        0
    };

    if n > 0 {
        selection.set_selected(target_selected);
    }
    selection.set_autoselect(was_autoselect);

    if n > 0 {
        let flags = if list_had_focus {
            ListScrollFlags::FOCUS
        } else {
            ListScrollFlags::NONE
        };
        if selected_was_deleted && list_had_focus {
            list_view.scroll_to(target_selected, flags, None);
        } else if saved_scroll > 0.0 && old_upper > 0.0 && old_len > 0 {
            // Re-anchor GTK4's virtualized `GtkListBase` (and its focus tracker if
            // focused) near the user's current viewport position so removing a row
            // at the bottom cannot cause `ListView` to reset focus/scroll to row 0.
            let old_max = (old_upper - old_page).max(0.0);
            let anchor_pos = if old_max > 0.0 && saved_scroll >= old_max - 2.0 {
                n - 1
            } else {
                let est = ((saved_scroll / old_upper) * f64::from(old_len)).floor() as u32;
                est.min(n - 1)
            };
            list_view.scroll_to(anchor_pos, flags, None);
        }
    }

    let restore = |adj: &gtk4::Adjustment, target: f64| {
        let lower = adj.lower();
        let max_v = (adj.upper() - adj.page_size()).max(lower);
        adj.set_value(target.clamp(lower, max_v));
    };
    restore(&vadj, saved_scroll);

    // Re-apply after the current idle cycle AND after the next frame clock layout pass,
    // because GTK4 `ListView` updates its virtualized anchor and `vadjustment` asynchronously
    // during `size_allocate`.
    let vadj_idle = vadj.clone();
    glib::idle_add_local_once(move || {
        let lower = vadj_idle.lower();
        let max_v = (vadj_idle.upper() - vadj_idle.page_size()).max(lower);
        vadj_idle.set_value(saved_scroll.clamp(lower, max_v));
    });

    let vadj_tick = vadj.clone();
    scrolled.add_tick_callback(move |_w, _clock| {
        let vadj_after_layout = vadj_tick.clone();
        glib::idle_add_local_once(move || {
            let lower = vadj_after_layout.lower();
            let max_v = (vadj_after_layout.upper() - vadj_after_layout.page_size()).max(lower);
            vadj_after_layout.set_value(saved_scroll.clamp(lower, max_v));
        });
        glib::ControlFlow::Break
    });
}

/// Collect all selected row indices from a GTK4 `Bitset` in ascending order.
pub fn bitset_positions(bitset: &Bitset) -> Vec<u32> {
    let mut out = Vec::with_capacity(bitset.size() as usize);
    if let Some((mut iter, first)) = BitsetIter::init_first(bitset) {
        out.push(first);
        while let Some(pos) = iter.next() {
            out.push(pos);
        }
    }
    out
}

/// Sync `model` with `clips` for a `MultiSelection`-backed `ListView` (Main Window),
/// preserving scroll position, re-selecting surviving clip IDs, and preventing
/// GTK4 `ListView` from jumping to the top on single or bulk deletes.
pub fn sync_clip_multi_list_view(
    model: &gio::ListStore,
    selection: &MultiSelection,
    list_view: &ListView,
    scrolled: &ScrolledWindow,
    clips: Vec<ClipRecord>,
    reset_view: bool,
    keep_empty_selection: bool,
) {
    let vadj = scrolled.vadjustment();
    let saved_scroll = vadj.value();
    let old_upper = vadj.upper();
    let old_page = vadj.page_size();
    let old_len = model.n_items();
    let list_had_focus = list_view.has_focus() || list_view.focus_child().is_some();

    let prev_positions = bitset_positions(&selection.selection());
    let first_prev_pos = prev_positions.first().copied();
    let prev_ids: HashSet<i64> = prev_positions
        .iter()
        .filter_map(|&pos| {
            model
                .item(pos)
                .and_downcast::<glib::BoxedAnyObject>()
                .map(|b| b.borrow::<ClipRecord>().id)
        })
        .collect();

    sync_clip_model(model, clips);

    let n = model.n_items();
    if reset_view {
        selection.unselect_all();
        if n > 0 && !keep_empty_selection {
            selection.select_item(0, true);
        }
        vadj.set_value(0.0);
        return;
    }

    // Re-select surviving clip IDs in a single selection update.
    let new_selection = Bitset::new_empty();
    let mut any_survived = false;
    if !prev_ids.is_empty() {
        for i in 0..n {
            if let Some(obj) = model.item(i).and_downcast::<glib::BoxedAnyObject>()
                && prev_ids.contains(&obj.borrow::<ClipRecord>().id)
            {
                new_selection.add(i);
                any_survived = true;
            }
        }
    }

    let mut fallback_pos: Option<u32> = None;
    if !any_survived && n > 0 && !keep_empty_selection {
        let target = first_prev_pos.map_or(0, |p| p.min(n - 1));
        new_selection.add(target);
        fallback_pos = Some(target);
    }

    let mask = Bitset::new_range(0, n.max(old_len));
    selection.set_selection(&new_selection, &mask);

    if n > 0 {
        let flags = if list_had_focus {
            ListScrollFlags::FOCUS
        } else {
            ListScrollFlags::NONE
        };
        if let Some(target) = fallback_pos
            && list_had_focus
        {
            list_view.scroll_to(target, flags, None);
        } else if saved_scroll > 0.0 && old_upper > 0.0 && old_len > 0 {
            let old_max = (old_upper - old_page).max(0.0);
            let anchor_pos = if old_max > 0.0 && saved_scroll >= old_max - 2.0 {
                n - 1
            } else {
                let est = ((saved_scroll / old_upper) * f64::from(old_len)).floor() as u32;
                est.min(n - 1)
            };
            list_view.scroll_to(anchor_pos, flags, None);
        }
    }

    let lower = vadj.lower();
    let max_v = (vadj.upper() - vadj.page_size()).max(lower);
    vadj.set_value(saved_scroll.clamp(lower, max_v));

    let vadj_idle = vadj.clone();
    glib::idle_add_local_once(move || {
        let lower = vadj_idle.lower();
        let max_v = (vadj_idle.upper() - vadj_idle.page_size()).max(lower);
        vadj_idle.set_value(saved_scroll.clamp(lower, max_v));
    });

    let vadj_tick = vadj.clone();
    scrolled.add_tick_callback(move |_w, _clock| {
        let vadj_after_layout = vadj_tick.clone();
        glib::idle_add_local_once(move || {
            let lower = vadj_after_layout.lower();
            let max_v = (vadj_after_layout.upper() - vadj_after_layout.page_size()).max(lower);
            vadj_after_layout.set_value(saved_scroll.clamp(lower, max_v));
        });
        glib::ControlFlow::Break
    });
}

/// Merge persistent and ephemeral clips into the canonical display order:
/// pinned clips first, then newest `last_used_at` first, then highest `id` first.
pub fn merge_and_sort_clips(mut persistent: Vec<ClipRecord>, ephemeral: Vec<ClipRecord>) -> Vec<ClipRecord> {
    if ephemeral.is_empty() {
        return persistent;
    }
    persistent.extend(ephemeral);
    persistent.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.last_used_at.cmp(&a.last_used_at))
            .then_with(|| b.id.cmp(&a.id))
    });
    persistent
}

const STYLE_CSS: &str = include_str!("style.css");

pub const ALL_CARD_CLASSES: &[&str] = &[
    "pf-card-text",
    "pf-card-code",
    "pf-card-url",
    "pf-card-color",
    "pf-card-email",
    "pf-card-phone",
    "pf-card-number",
    "pf-card-image",
    "pf-card-files",
    "pf-card-ephemeral",
];

pub fn card_css_class(kind: ClipKind, is_ephemeral: bool) -> &'static str {
    if is_ephemeral {
        return "pf-card-ephemeral";
    }
    match kind {
        ClipKind::Text => "pf-card-text",
        ClipKind::Code => "pf-card-code",
        ClipKind::Url => "pf-card-url",
        ClipKind::Color => "pf-card-color",
        ClipKind::Email => "pf-card-email",
        ClipKind::Phone => "pf-card-phone",
        ClipKind::Number => "pf-card-number",
        ClipKind::Image => "pf-card-image",
        ClipKind::Files => "pf-card-files",
    }
}

pub fn kind_display_name(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Text => "Text",
        ClipKind::Code => "Code",
        ClipKind::Url => "Links",
        ClipKind::Color => "Colors",
        ClipKind::Email => "Email",
        ClipKind::Phone => "Phone",
        ClipKind::Number => "Numbers",
        ClipKind::Image => "Images",
        ClipKind::Files => "Files",
    }
}

pub fn kind_icon_name(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Image => "image-x-generic-symbolic",
        ClipKind::Files => "folder-documents-symbolic",
        ClipKind::Code => "utilities-terminal-symbolic",
        ClipKind::Url => "insert-link-symbolic",
        ClipKind::Color => "applications-graphics-symbolic",
        ClipKind::Email => "mail-unread-symbolic",
        ClipKind::Phone => "call-start-symbolic",
        ClipKind::Number => "accessories-calculator-symbolic",
        ClipKind::Text => "edit-paste-symbolic",
    }
}

/// Load PasteFlow's lightweight stylesheet onto the default GDK display.
pub fn install_css() {
    let provider = CssProvider::new();
    provider.load_from_string(STYLE_CSS);
    if let Some(display) = Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Format a Unix-millisecond timestamp as a concise relative string ("just now", "4 m ago", etc.).
pub fn format_relative_time(ts_ms: i64, now_ms: i64) -> String {
    let diff_sec = (now_ms - ts_ms).max(0) / 1000;
    if diff_sec < 15 {
        "just now".to_string()
    } else if diff_sec < 60 {
        format!("{diff_sec} s ago")
    } else if diff_sec < 3600 {
        format!("{} m ago", diff_sec / 60)
    } else if diff_sec < 86_400 {
        format!("{} h ago", diff_sec / 3600)
    } else {
        format!("{} d ago", diff_sec / 86_400)
    }
}

/// Format a byte count for human display.
pub fn format_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KiB", b / 1024.0)
    } else {
        format!("{:.1} MiB", b / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_time_formatting() {
        let now = 10_000_000_000i64;
        assert_eq!(format_relative_time(now - 5_000, now), "just now");
        assert_eq!(format_relative_time(now - 45_000, now), "45 s ago");
        assert_eq!(format_relative_time(now - 240_000, now), "4 m ago");
        assert_eq!(format_relative_time(now - 7_200_000, now), "2 h ago");
        assert_eq!(format_relative_time(now - 172_800_000, now), "2 d ago");
    }

    #[test]
    fn byte_size_formatting() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
    }

    fn dummy_clip(id: i64, pinned: bool, last_used_at: i64) -> ClipRecord {
        ClipRecord {
            id,
            kind: ClipKind::Text,
            content_hash: [id as u8; 32],
            title: None,
            preview: format!("clip-{id}"),
            search_text: format!("clip-{id}"),
            meta: None,
            byte_size: 10,
            space_id: 1,
            pinned,
            selection: pf_core::model::SelectionKind::Clipboard,
            source_app: None,
            created_at: last_used_at,
            last_used_at,
            copy_count: 1,
            expires_at: None,
            image: None,
        }
    }

    #[test]
    fn merge_and_sort_keeps_pinned_top_and_merges_ephemeral_by_recency() {
        let persistent = vec![
            dummy_clip(1, true, 100),
            dummy_clip(3, false, 300),
            dummy_clip(2, false, 150),
        ];
        let ephemeral = vec![dummy_clip(-1, false, 250)];
        let merged = merge_and_sort_clips(persistent, ephemeral);
        let ids: Vec<i64> = merged.into_iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![1, 3, -1, 2]);
    }

    #[test]
    fn sync_clip_model_handles_delete_and_single_item_moves() {
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let ids_in = |m: &gio::ListStore| -> Vec<i64> {
            (0..m.n_items())
                .map(|i| {
                    m.item(i)
                        .unwrap()
                        .downcast::<glib::BoxedAnyObject>()
                        .unwrap()
                        .borrow::<ClipRecord>()
                        .id
                })
                .collect()
        };

        // Initial populate
        sync_clip_model(
            &model,
            vec![
                dummy_clip(1, true, 100),
                dummy_clip(4, false, 400),
                dummy_clip(3, false, 300),
                dummy_clip(2, false, 200),
            ],
        );
        assert_eq!(ids_in(&model), vec![1, 4, 3, 2]);

        // Re-copying clip 2 moves it up below pinned clip 1
        sync_clip_model(
            &model,
            vec![
                dummy_clip(1, true, 100),
                dummy_clip(2, false, 500),
                dummy_clip(4, false, 400),
                dummy_clip(3, false, 300),
            ],
        );
        assert_eq!(ids_in(&model), vec![1, 2, 4, 3]);

        // Deleting bottom item 3
        sync_clip_model(
            &model,
            vec![
                dummy_clip(1, true, 100),
                dummy_clip(2, false, 500),
                dummy_clip(4, false, 400),
            ],
        );
        assert_eq!(ids_in(&model), vec![1, 2, 4]);
    }

    #[test]
    #[ignore = "requires a display (run under xvfb-run)"]
    fn gtk_listview_delete_at_bottom_does_not_jump_to_top() {
        use gtk4::{Label, ListItem, PolicyType, SignalListItemFactory, Window};

        gtk4::init().expect("gtk4::init");
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = SingleSelection::new(Some(model.clone()));
        let factory = SignalListItemFactory::new();
        factory.connect_setup(|_, obj| {
            let item = obj.downcast_ref::<ListItem>().unwrap();
            let lbl = Label::new(None);
            lbl.set_height_request(60);
            item.set_child(Some(&lbl));
        });
        factory.connect_bind(|_, obj| {
            let item = obj.downcast_ref::<ListItem>().unwrap();
            let boxed = item.item().unwrap().downcast::<glib::BoxedAnyObject>().unwrap();
            let clip = boxed.borrow::<ClipRecord>();
            let lbl = item.child().unwrap().downcast::<Label>().unwrap();
            lbl.set_text(&clip.preview);
        });

        let list_view = ListView::new(Some(selection.clone()), Some(factory));
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .min_content_height(300)
            .child(&list_view)
            .build();
        let win = Window::builder()
            .default_width(400)
            .default_height(300)
            .child(&scrolled)
            .build();

        let mut clips: Vec<ClipRecord> = (1..=60)
            .rev()
            .map(|i| dummy_clip(i, false, i * 100))
            .collect();
        sync_clip_list_view(&model, &selection, &list_view, &scrolled, clips.clone(), true);
        win.present();

        let pump = |ms: u64| {
            let ctx = glib::MainContext::default();
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(ms) {
                ctx.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };

        pump(150);

        // Scroll to the very bottom and select the last item (index 59)
        let vadj = scrolled.vadjustment();
        let max_v = (vadj.upper() - vadj.page_size()).max(0.0);
        assert!(max_v > 500.0, "expected scrollable list, got max_v={max_v}");
        vadj.set_value(max_v);
        selection.set_selected(59);
        pump(150);

        let before_scroll = vadj.value();
        assert!(before_scroll > 500.0, "expected scrolled near bottom, got {before_scroll}");

        // Delete the bottom item (index 59)
        clips.pop();
        sync_clip_list_view(&model, &selection, &list_view, &scrolled, clips.clone(), false);
        pump(200);

        let after_scroll = vadj.value();
        assert_eq!(selection.selected(), 58, "selection should move to new bottom item 58, not 0");
        assert!(
            after_scroll > 500.0,
            "deleting bottom item jumped scroll to top! before={before_scroll}, after={after_scroll}"
        );

        // Also test deleting bottom item when row 0 is selected (mouse-wheel scroll + trash button click)
        selection.set_selected(0);
        pump(50);
        let max_v2 = (vadj.upper() - vadj.page_size()).max(0.0);
        vadj.set_value(max_v2);
        pump(100);
        let before_scroll2 = vadj.value();
        clips.pop();
        sync_clip_list_view(&model, &selection, &list_view, &scrolled, clips.clone(), false);
        pump(200);
        let after_scroll2 = vadj.value();
        assert!(
            after_scroll2 > 500.0,
            "deleting bottom item (with row 0 selected) jumped scroll to top! before={before_scroll2}, after={after_scroll2}"
        );

        // Delete 5 more items at the bottom in a row
        for _ in 0..5 {
            let before = vadj.value();
            clips.pop();
            sync_clip_list_view(&model, &selection, &list_view, &scrolled, clips.clone(), false);
            pump(100);
            let after = vadj.value();
            assert!(
                after > 500.0 && (before - after).abs() < 200.0,
                "repeated bottom delete jumped! before={before}, after={after}"
            );
        }

        // Re-copying the bottom item (bumping it to index 0) should also keep scroll near bottom
        let before_copy = vadj.value();
        let mut bumped = clips.pop().unwrap();
        bumped.last_used_at = 999_999;
        clips.insert(0, bumped);
        sync_clip_list_view(&model, &selection, &list_view, &scrolled, clips, false);
        pump(200);
        let after_copy = vadj.value();
        assert!(
            after_copy > 500.0,
            "bumping bottom item to top jumped scroll! before={before_copy}, after={after_copy}"
        );

        win.close();
    }

    #[test]
    #[ignore = "requires a display (run under xvfb-run)"]
    fn gtk_multiselection_bulk_delete_at_bottom_does_not_jump_to_top() {
        use gtk4::{Label, ListItem, PolicyType, SignalListItemFactory, Window};

        gtk4::init().expect("gtk4::init");
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = MultiSelection::new(Some(model.clone()));
        let factory = SignalListItemFactory::new();
        factory.connect_setup(|_, obj| {
            let item = obj.downcast_ref::<ListItem>().unwrap();
            let lbl = Label::new(None);
            lbl.set_height_request(60);
            item.set_child(Some(&lbl));
        });
        factory.connect_bind(|_, obj| {
            let item = obj.downcast_ref::<ListItem>().unwrap();
            let boxed = item.item().unwrap().downcast::<glib::BoxedAnyObject>().unwrap();
            let clip = boxed.borrow::<ClipRecord>();
            let lbl = item.child().unwrap().downcast::<Label>().unwrap();
            lbl.set_text(&clip.preview);
        });

        let list_view = ListView::new(Some(selection.clone()), Some(factory));
        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .min_content_height(300)
            .child(&list_view)
            .build();
        let win = Window::builder()
            .default_width(400)
            .default_height(300)
            .child(&scrolled)
            .build();

        let mut clips: Vec<ClipRecord> = (1..=60)
            .rev()
            .map(|i| dummy_clip(i, false, i * 100))
            .collect();
        sync_clip_multi_list_view(&model, &selection, &list_view, &scrolled, clips.clone(), true, false);
        win.present();

        let pump = |ms: u64| {
            let ctx = glib::MainContext::default();
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(ms) {
                ctx.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };

        pump(150);

        let vadj = scrolled.vadjustment();
        let max_v = (vadj.upper() - vadj.page_size()).max(0.0);
        vadj.set_value(max_v);
        pump(100);

        // Select the last 5 items (55..60) and bulk delete them
        selection.unselect_all();
        for pos in 55..60 {
            selection.select_item(pos, false);
        }
        assert_eq!(bitset_positions(&selection.selection()), vec![55, 56, 57, 58, 59]);
        let before = vadj.value();
        clips.truncate(55);
        sync_clip_multi_list_view(&model, &selection, &list_view, &scrolled, clips, false, false);
        pump(200);

        let after = vadj.value();
        assert!(
            after > 500.0,
            "bulk deleting bottom 5 items jumped scroll to top! before={before}, after={after}"
        );
        assert_eq!(bitset_positions(&selection.selection()), vec![54]);

        win.close();
    }
}
