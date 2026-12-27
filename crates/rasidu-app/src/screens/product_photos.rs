//! The Photos card of the product form and the photo dialog. The products screen calls `init` and `load`.
//! A photo change saves at once (the back end writes the files and the record). It is not part of "Save product".

use std::cell::{Cell, RefCell};

use rasidu_api::*;
use slint::ComponentHandle;

use super::purchases::kit;
use crate::app::{bg, ctx, err_text, model, toast};
use crate::photos::{self, Pixels};
use crate::{AppWindow, PhotoTile, ProductsState};

#[derive(Default)]
struct Card {
    /// The product in the editor. `None` = a new product (no photos before the first save).
    product_id: Option<Id>,
    name: String,
    photos: Vec<ProductPhoto>,
}

thread_local! {
    static CARD: RefCell<Card> = RefCell::new(Card::default());
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static VSEQ: Cell<u64> = const { Cell::new(0) };
}

fn card<R>(f: impl FnOnce(&mut Card) -> R) -> R {
    CARD.with(|c| f(&mut c.borrow_mut()))
}

/// The note of the card for a number of photos.
pub fn note_text(is_new: bool, count: usize) -> String {
    if is_new {
        return "Save the product first. Then you can add photos.".into();
    }
    match count {
        0 => format!("No photo yet. Add up to {MAX_PRODUCT_PHOTOS} JPG or PNG photos. The first photo is the main photo."),
        n if n >= MAX_PRODUCT_PHOTOS => format!("{n} of {MAX_PRODUCT_PHOTOS} photos. Remove a photo to add a different one."),
        n => format!("{n} of {MAX_PRODUCT_PHOTOS} photos. A change saves at once. Click a photo to see it at full size."),
    }
}

/// Reads the photos of the product in the editor. `None` = a new product.
pub fn load(ui: &AppWindow, product_id: Option<Id>, name: &str) {
    let g = ui.global::<ProductsState>();
    card(|c| {
        c.product_id = product_id.clone();
        c.name = name.to_string();
        c.photos.clear();
    });
    g.set_v_open(false);
    g.set_e_photos(model(vec![]));
    g.set_e_photo_busy(false);
    g.set_e_photo_can_add(product_id.is_some());
    g.set_e_photo_note(note_text(product_id.is_none(), 0).into());
    let Some(id) = product_id else { return };
    refresh(ui, id);
}

fn refresh(_ui: &AppWindow, id: Id) {
    let n = kit::next(&SEQ);
    bg(
        move |b| {
            let list = b.product_photos(&id)?;
            let pixels: Vec<Option<Pixels>> = list
                .iter()
                .map(|p| photos::thumb_pixels(&p.thumb_path))
                .collect();
            Ok::<_, ApiError>((list, pixels))
        },
        move |ui, r| {
            if !kit::is_current(&SEQ, n) {
                return;
            }
            match r {
                Ok((list, pixels)) => show(ui, list, pixels),
                Err(ApiError::NotImplemented) => {}
                Err(e) => ui
                    .global::<ProductsState>()
                    .set_e_photo_note(err_text(&e).into()),
            }
        },
    );
}

fn show(ui: &AppWindow, list: Vec<ProductPhoto>, pixels: Vec<Option<Pixels>>) {
    let g = ui.global::<ProductsState>();
    let tiles: Vec<PhotoTile> = list
        .iter()
        .zip(&pixels)
        .map(|(p, px)| PhotoTile {
            id: p.id.as_str().into(),
            thumb: photos::image(px.as_ref()),
            has_thumb: px.is_some(),
            main: p.is_main,
        })
        .collect();
    g.set_e_photos(model(tiles));
    g.set_e_photo_busy(false);
    g.set_e_photo_can_add(list.len() < MAX_PRODUCT_PHOTOS);
    g.set_e_photo_note(note_text(false, list.len()).into());
    card(|c| c.photos = list);
}

/// After a change: show the new list, and tell the lists that show the main photo.
fn changed(ui: &AppWindow, r: ApiResult<Vec<ProductPhoto>>, ok_text: &str) {
    let g = ui.global::<ProductsState>();
    match r {
        Ok(list) => {
            let pixels: Vec<Option<Pixels>> = list
                .iter()
                .map(|p| photos::thumb_pixels(&p.thumb_path))
                .collect();
            show(ui, list, pixels);
            if !ok_text.is_empty() {
                toast(ui, ok_text, 3);
            }
            crate::checkout::photos_changed();
            super::products::reload(ui);
        }
        Err(e) => {
            g.set_e_photo_busy(false);
            toast(ui, &err_text(&e), 2);
        }
    }
}

fn add(ui: &AppWindow) {
    let Some(id) = card(|c| c.product_id.clone()) else {
        toast(ui, "Save the product first. Then you can add photos.", 2);
        return;
    };
    // The native dialog is modal. It runs on the UI thread.
    let Some(path) = photos::pick_photo_file() else {
        return;
    };
    add_from(ui, id, path.display().to_string());
}

/// Adds a photo from a file path (the dialog, and the debug step `photo_add:PATH`).
pub fn add_from(ui: &AppWindow, id: Id, path: String) {
    ui.global::<ProductsState>().set_e_photo_busy(true);
    let cx = ctx();
    bg(
        move |b| {
            b.add_product_photo(&cx, &id, &path)?;
            b.product_photos(&id)
        },
        |ui, r| changed(ui, r, "Photo added."),
    );
}

fn remove(ui: &AppWindow, index: usize) {
    let Some(photo) = card(|c| c.photos.get(index).cloned()) else {
        return;
    };
    crate::shell_menu::confirm(
        ui,
        "Remove the photo?",
        "The photo file is deleted from this computer. You cannot undo this.",
        "Remove",
        move |ui| {
            ui.global::<ProductsState>().set_e_photo_busy(true);
            let cx = ctx();
            photos::forget(&photo.thumb_path);
            bg(
                move |b| b.remove_product_photo(&cx, &photo.id),
                |ui, r| changed(ui, r, "Photo removed."),
            );
        },
    );
}

fn set_main(ui: &AppWindow, index: usize) {
    let Some(photo) = card(|c| c.photos.get(index).cloned()) else {
        return;
    };
    ui.global::<ProductsState>().set_e_photo_busy(true);
    let cx = ctx();
    bg(
        move |b| b.set_main_product_photo(&cx, &photo.id),
        |ui, r| changed(ui, r, "Main photo set."),
    );
}

/// Opens the photo dialog on a photo. The full photo decodes on the worker thread.
fn open(ui: &AppWindow, index: usize) {
    let Some((photo, count, name)) = card(|c| {
        c.photos
            .get(index)
            .cloned()
            .map(|p| (p, c.photos.len(), c.name.clone()))
    }) else {
        return;
    };
    let g = ui.global::<ProductsState>();
    g.set_v_index(index as i32);
    g.set_v_count(count as i32);
    g.set_v_title(
        format!(
            "{name}: photo {} of {count}{}",
            index + 1,
            if photo.is_main { " (main photo)" } else { "" }
        )
        .into(),
    );
    g.set_v_loading(true);
    g.set_v_open(true);
    let n = kit::next(&VSEQ);
    let path = photo.path.clone();
    bg(
        move |_| photos::view_pixels(&path),
        move |ui, px| {
            if !kit::is_current(&VSEQ, n) {
                return;
            }
            let g = ui.global::<ProductsState>();
            g.set_v_loading(false);
            match px {
                Some(px) => g.set_v_image(photos::image(Some(&px))),
                None => {
                    g.set_v_image(slint::Image::default());
                    toast(ui, "The photo file cannot be read.", 2);
                }
            }
        },
    );
}

pub fn init(ui: &AppWindow) {
    let g = ui.global::<ProductsState>();
    macro_rules! on {
        ($setter:ident, |$ui:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = ui.as_weak();
            g.$setter(move |$($arg),*| {
                if let Some($ui) = weak.upgrade() {
                    let $ui = &$ui;
                    $body;
                }
            });
        }};
    }
    on!(on_e_photo_add, |ui| add(ui));
    on!(on_e_photo_remove, |ui, i| remove(ui, i.max(0) as usize));
    on!(on_e_photo_main, |ui, i| set_main(ui, i.max(0) as usize));
    on!(on_e_photo_open, |ui, i| open(ui, i.max(0) as usize));
    on!(on_v_step, |ui, d| {
        let g = ui.global::<ProductsState>();
        let next = g.get_v_index() + d;
        if next >= 0 && next < g.get_v_count() {
            open(ui, next as usize);
        }
    });
}

/// Debug steps for screen captures. `photo_add:PATH` adds a photo to the product in the editor.
/// `photo_edit:I` opens the editor of list row I. `photo_open:I` opens photo I at full size. `photo_import:DIR` runs the import of Settings > Import.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str, arg: &str) {
    match name {
        "photo_add" => {
            if let Some(id) = card(|c| c.product_id.clone()) {
                add_from(ui, id, arg.to_string());
            }
        }
        // `photo_edit:I` opens the editor of row I of the products list.
        "photo_edit" => {
            let g = ui.global::<ProductsState>();
            g.invoke_open(arg.parse().unwrap_or(0));
            g.invoke_d_edit();
        }
        "photo_open" => open(ui, arg.parse().unwrap_or(0)),
        "photo_import" => {
            let st = ui.global::<crate::SettingsState>();
            st.set_photo_dir(arg.into());
            st.invoke_action("photo-import".into(), "".into());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_follow_the_count() {
        assert!(note_text(true, 0).starts_with("Save the product first"));
        assert!(note_text(false, 0).contains("up to 6"));
        assert!(note_text(false, 2).starts_with("2 of 6 photos"));
        assert!(note_text(false, 6).contains("Remove a photo"));
    }
}
