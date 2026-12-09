//! Low-level `contenteditable` WYSIWYG, Selection/Range, FileReader, and pasted-image
//! helpers for the Rust-WASM Compose window (`src/compose.rs`).

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::Promise;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, CanvasRenderingContext2d, Element, FileReader, HtmlCanvasElement, HtmlDocument,
    HtmlElement, HtmlImageElement, Node, Range, Response,
};

fn html_document() -> Option<HtmlDocument> {
    web_sys::window()?
        .document()?
        .dyn_into::<HtmlDocument>()
        .ok()
}

pub fn exec_cmd(cmd: &str, value: Option<&str>) -> bool {
    let Some(doc) = html_document() else {
        return false;
    };
    match value {
        Some(v) => doc
            .exec_command_with_show_ui_and_value(cmd, false, v)
            .unwrap_or(false),
        None => doc.exec_command(cmd).unwrap_or(false),
    }
}

pub fn query_cmd_state(cmd: &str) -> bool {
    html_document()
        .and_then(|d| d.query_command_state(cmd).ok())
        .unwrap_or(false)
}

/// Clones the current `Range` if the caret/selection lies inside `editor`.
pub fn save_selection_in(editor: &Node) -> Option<Range> {
    let sel = web_sys::window()?.get_selection().ok().flatten()?;
    if sel.range_count() == 0 {
        return None;
    }
    let anchor = sel.anchor_node()?;
    if !editor.contains(Some(&anchor)) {
        return None;
    }
    sel.get_range_at(0).ok().map(|r| r.clone_range())
}

/// Restores a previously saved `Range` inside `editor`.
pub fn restore_selection_in(editor: &HtmlElement, saved: &Option<Range>) {
    let _ = editor.focus();
    let Some(range) = saved else {
        return;
    };
    if let Some(sel) = web_sys::window().and_then(|w| w.get_selection().ok().flatten()) {
        let _ = sel.remove_all_ranges();
        let _ = sel.add_range(range);
    }
}

/// Applies an exact point font size to the current selection (or inserts a zero-width span at caret),
/// preserving the exact partial or multi-node selection inside `editor`.
pub fn apply_font_size_pt(editor: &HtmlElement, saved: &Option<Range>, pt: u32) -> u32 {
    let clamped = pt.clamp(8, 72);
    // Only restore `saved` if the live selection is not already inside `editor`
    // (e.g. when focus moved to the `<select>` font-size dropdown).
    let live_in_editor = web_sys::window()
        .and_then(|w| w.get_selection().ok().flatten())
        .and_then(|s| (s.range_count() > 0).then(|| s.anchor_node()).flatten())
        .map(|n| editor.contains(Some(&n)))
        .unwrap_or(false);
    if !live_in_editor {
        restore_selection_in(editor, saved);
    } else {
        let _ = editor.focus();
    }

    let is_non_collapsed = web_sys::window()
        .and_then(|w| w.get_selection().ok().flatten())
        .map(|s| !s.is_collapsed())
        .unwrap_or(false);

    if is_non_collapsed {
        let _ = exec_cmd("fontSize", Some("7"));
        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
            if let Ok(fonts) = editor.query_selector_all("font[size=\"7\"]") {
                let mut els = Vec::new();
                for i in 0..fonts.length() {
                    if let Some(el) = fonts.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        els.push(el);
                    }
                }
                let mut created_spans: Vec<Element> = Vec::with_capacity(els.len());
                for el in els {
                    if let Ok(span) = doc.create_element("span") {
                        let _ = span.set_attribute("style", &format!("font-size:{clamped}pt"));
                        while let Some(child) = el.first_child() {
                            let _ = span.append_child(&child);
                        }
                        // Strip any nested inline `font-size` so outer resize always takes effect.
                        if let Ok(styled) = span.query_selector_all("[style]") {
                            for j in 0..styled.length() {
                                if let Some(h) = styled
                                    .item(j)
                                    .and_then(|n| n.dyn_into::<HtmlElement>().ok())
                                {
                                    let _ = h.style().remove_property("font-size");
                                }
                            }
                        }
                        let _ = el.replace_with_with_node_1(&span);
                        created_spans.push(span);
                    }
                }
                // Re-select the newly inserted span(s) so partial-word/partial-line
                // selections stay highlighted after replacing `<font>` nodes.
                if let (Some(first), Some(last)) = (created_spans.first(), created_spans.last()) {
                    if let (Ok(range), Some(sel)) = (
                        doc.create_range(),
                        web_sys::window().and_then(|w| w.get_selection().ok().flatten()),
                    ) {
                        let first_node: &Node = first.as_ref();
                        let last_node: &Node = last.as_ref();
                        if range.set_start(first_node, 0).is_ok()
                            && range
                                .set_end(last_node, last_node.child_nodes().length())
                                .is_ok()
                        {
                            let _ = sel.remove_all_ranges();
                            let _ = sel.add_range(&range);
                        }
                    }
                }
            }
        }
    } else {
        let _ = exec_cmd(
            "insertHTML",
            Some(&format!("<span style=\"font-size:{clamped}pt\">&#8203;</span>")),
        );
    }
    clamped
}

/// Reads a browser `Blob` / `File` into a `data:...;base64,...` string asynchronously.
pub async fn blob_to_data_url(blob: &Blob) -> Result<String, String> {
    let reader = FileReader::new().map_err(|e| format!("FileReader::new failed: {e:?}"))?;
    let reader_clone = reader.clone();
    let promise = Promise::new(&mut |resolve, reject| {
        let r_ok = reader_clone.clone();
        let on_load = Closure::once(move |_ev: web_sys::Event| {
            let res = r_ok.result().unwrap_or(JsValue::from_str(""));
            let _ = resolve.call1(&JsValue::NULL, &res);
        });
        let on_err = Closure::once(move |_ev: web_sys::Event| {
            let _ = reject.call1(&JsValue::NULL, &JsValue::from_str("FileReader failed"));
        });
        reader_clone.set_onload(Some(on_load.as_ref().unchecked_ref()));
        reader_clone.set_onerror(Some(on_err.as_ref().unchecked_ref()));
        on_load.forget();
        on_err.forget();
    });
    reader
        .read_as_data_url(blob)
        .map_err(|e| format!("readAsDataURL failed: {e:?}"))?;
    let val = JsFuture::from(promise)
        .await
        .map_err(|e| format!("FileReader error: {e:?}"))?;
    Ok(val.as_string().unwrap_or_default())
}

async fn wait_for_image_load(img: &HtmlImageElement) {
    if img.complete() && img.natural_width() > 0 {
        return;
    }
    let img_c = img.clone();
    let promise = Promise::new(&mut |resolve, _reject| {
        let r1 = resolve.clone();
        let on_load = Closure::once(move |_ev: web_sys::Event| {
            let _ = r1.call0(&JsValue::NULL);
        });
        let on_err = Closure::once(move |_ev: web_sys::Event| {
            let _ = resolve.call0(&JsValue::NULL);
        });
        img_c.set_onload(Some(on_load.as_ref().unchecked_ref()));
        img_c.set_onerror(Some(on_err.as_ref().unchecked_ref()));
        on_load.forget();
        on_err.forget();
    });
    let _ = JsFuture::from(promise).await;
}

async fn convert_blob_img(img: &HtmlImageElement) -> bool {
    let src = img.get_attribute("src").unwrap_or_default();
    if !src.starts_with("blob:") {
        return false;
    }

    let mut data_url: Option<String> = None;
    if let Some(win) = web_sys::window() {
        if let Ok(resp_val) = JsFuture::from(win.fetch_with_str(&src)).await {
            if let Ok(resp) = resp_val.dyn_into::<Response>() {
                if resp.ok() {
                    if let Ok(blob_prom) = resp.blob() {
                        if let Ok(blob_val) = JsFuture::from(blob_prom).await {
                            if let Ok(blob) = blob_val.dyn_into::<Blob>() {
                                if blob.size() > 0.0 {
                                    if let Ok(cand) = blob_to_data_url(&blob).await {
                                        let low = cand.to_ascii_lowercase();
                                        if low.starts_with("data:image/") && low.contains(";base64,") {
                                            data_url = Some(cand);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if data_url.is_none() {
        wait_for_image_load(img).await;
        if img.natural_width() > 0 && img.natural_height() > 0 {
            if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                if let Ok(canvas_el) = doc.create_element("canvas") {
                    if let Ok(canvas) = canvas_el.dyn_into::<HtmlCanvasElement>() {
                        canvas.set_width(img.natural_width());
                        canvas.set_height(img.natural_height());
                        if let Ok(Some(ctx_obj)) = canvas.get_context("2d") {
                            if let Ok(ctx) = ctx_obj.dyn_into::<CanvasRenderingContext2d>() {
                                if ctx.draw_image_with_html_image_element(img, 0.0, 0.0).is_ok() {
                                    if let Ok(png_url) = canvas.to_data_url_with_type("image/png") {
                                        data_url = Some(png_url);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let Some(final_url) = data_url else {
        return false;
    };
    let _ = img.set_attribute("src", &final_url);
    if img.get_attribute("data-filename").unwrap_or_default().is_empty() {
        let _ = img.set_attribute("data-filename", "clipboard-image.png");
    }
    true
}

/// Converts any browser-created `blob:` `<img>` tags inside `editor` to persistent `data:image/...` URIs.
pub async fn normalize_blob_images_in_editor(editor: &HtmlElement) -> usize {
    let Ok(nodes) = editor.query_selector_all("img[src^=\"blob:\"]") else {
        return 0;
    };
    let mut imgs = Vec::new();
    for i in 0..nodes.length() {
        if let Some(img) = nodes.item(i).and_then(|n| n.dyn_into::<HtmlImageElement>().ok()) {
            imgs.push(img);
        }
    }
    let mut converted = 0usize;
    for img in imgs {
        if convert_blob_img(&img).await {
            converted += 1;
        }
    }
    converted
}

/// Inserts an `<img>` with `data_url` at the saved selection inside `editor`, returning the new element.
pub fn insert_image_data_url(
    editor: &HtmlElement,
    saved: &Option<Range>,
    data_url: &str,
    label: &str,
) -> Option<HtmlImageElement> {
    let doc = web_sys::window()?.document()?;
    restore_selection_in(editor, saved);
    let img = doc
        .create_element("img")
        .ok()?
        .dyn_into::<HtmlImageElement>()
        .ok()?;
    img.set_src(data_url);
    img.set_alt(if label.is_empty() { "Inline image" } else { label });
    let _ = img.set_attribute(
        "data-filename",
        if label.is_empty() { "pasted-image.png" } else { label },
    );

    let inserted_at_sel = web_sys::window()
        .and_then(|w| w.get_selection().ok().flatten())
        .and_then(|sel| {
            if sel.range_count() == 0 {
                return None;
            }
            let anchor = sel.anchor_node()?;
            if !editor.contains(Some(&anchor)) {
                return None;
            }
            let range = sel.get_range_at(0).ok()?;
            let _ = range.delete_contents();
            let _ = range.insert_node(&img);
            let _ = range.set_start_after(&img);
            range.collapse_with_to_start(true);
            let _ = sel.remove_all_ranges();
            let _ = sel.add_range(&range);
            Some(())
        })
        .is_some();

    if !inserted_at_sel {
        let _ = editor.append_child(&img);
    }
    Some(img)
}

/// Wires pointer-drag on `.modal-card > .modal-header` elements inside the Compose window.
pub fn init_draggable_modals() {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Ok(cards) = doc.query_selector_all(".modal-card") else {
        return;
    };
    for i in 0..cards.length() {
        let Some(card) = cards.item(i).and_then(|n| n.dyn_into::<HtmlElement>().ok()) else {
            continue;
        };
        let Some(header) = card
            .query_selector(".modal-header")
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        else {
            continue;
        };
        if header.get_attribute("data-drag-init").is_some() {
            continue;
        }
        let _ = header.set_attribute("data-drag-init", "1");
        let _ = header.style().set_property("cursor", "move");

        let state = Rc::new(RefCell::new((false, 0.0f64, 0.0f64, 0.0f64, 0.0f64)));

        let st_down = Rc::clone(&state);
        let card_down = card.clone();
        let hdr_down = header.clone();
        let on_down = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
            if e.button() != 0 {
                return;
            }
            if let Some(el) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                if el.closest("button, input, select").ok().flatten().is_some() {
                    return;
                }
            }
            let ox = card_down
                .get_attribute("data-drag-x")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            let oy = card_down
                .get_attribute("data-drag-y")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            *st_down.borrow_mut() = (true, e.client_x() as f64, e.client_y() as f64, ox, oy);
            let _ = hdr_down.set_pointer_capture(e.pointer_id());
            e.prevent_default();
        });

        let st_move = Rc::clone(&state);
        let card_move = card.clone();
        let on_move = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
            let (dragging, sx, sy, ox, oy) = *st_move.borrow();
            if !dragging {
                return;
            }
            let dx = ox + (e.client_x() as f64 - sx);
            let dy = oy + (e.client_y() as f64 - sy);
            let _ = card_move.set_attribute("data-drag-x", &dx.to_string());
            let _ = card_move.set_attribute("data-drag-y", &dy.to_string());
            let _ = card_move
                .style()
                .set_property("transform", &format!("translate({dx}px, {dy}px)"));
        });

        let st_up = Rc::clone(&state);
        let on_up = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |_| {
            st_up.borrow_mut().0 = false;
        });

        let _ = header.add_event_listener_with_callback("pointerdown", on_down.as_ref().unchecked_ref());
        let _ = header.add_event_listener_with_callback("pointermove", on_move.as_ref().unchecked_ref());
        let _ = header.add_event_listener_with_callback("pointerup", on_up.as_ref().unchecked_ref());
        let _ = header.add_event_listener_with_callback("pointercancel", on_up.as_ref().unchecked_ref());
        on_down.forget();
        on_move.forget();
        on_up.forget();
    }
}
