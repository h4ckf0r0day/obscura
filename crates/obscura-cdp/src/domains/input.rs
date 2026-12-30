use serde_json::{json, Value};

use crate::dispatch::CdpContext;

/// Embed a string as a JS string literal (double-quoted, with backslash,
/// quotes, and control characters escaped) for interpolation into generated
/// KeyboardEvent scripts. A plain `replace('\'', ...)` misses newline / NUL /
/// U+2028-29, which terminate the literal and silently drop the event.
fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

// Insert `text` at the caret, replacing any non-collapsed selection the way a
// real browser does when you type over selected text (for example after a
// triple-click select-all). selectionStart is null during ordinary typing, so
// the legacy append path is kept when no selection is tracked.
//
// The text is embedded as a JSON string literal rather than escaped by hand
// into single quotes. JSON string syntax is a subset of JavaScript's, so this
// covers the quote and the backslash of issue #433 and the control characters
// they left out: a newline inside a single-quoted literal is a syntax error,
// so the whole snippet was dropped and nothing was inserted. obscura-mcp
// already builds its typing snippet this way.
fn insert_text_js(text: &str, ime_commit: bool) -> String {
    let literal = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        "(function() {{\
            var t = document.activeElement;\
            if (!t || (t.localName !== 'input' && t.localName !== 'textarea')) return;\
            if (globalThis.__obscura_isDisabled(t)) return;\
            if (!{ime_commit} && t.hasAttribute('readonly')) return;\
            var ins = {text};\
            var commitStart = {ime_commit} ? t.selectionStart : null;\
            if ({ime_commit} && commitStart == null) commitStart = (t.value || '').length;\
            var before = globalThis.__obscura_markTrusted(new InputEvent('beforeinput', {{bubbles:true,composed:true,cancelable:true,data:ins,inputType:'insertText'}}));\
            if (!globalThis.__obscura_dispatchDomEvent(t, before)) return;\
            if (t.hasAttribute('readonly') || globalThis.__obscura_isDisabled(t)) return;\
            var v = t.value || '';\
            var s = t.selectionStart, e = t.selectionEnd;\
            if (s == null) {{\
                globalThis.__obscura_setFieldValue(t, 'value', v + ins);\
            }} else {{\
                s = Math.max(0, Math.min(s, v.length));\
                e = (e == null) ? s : Math.max(0, Math.min(e, v.length));\
                var lo = Math.min(s, e), hi = Math.max(s, e);\
                globalThis.__obscura_setFieldValue(t, 'value', v.slice(0, lo) + ins + v.slice(hi));\
                var caret = Math.max(0, Math.min((commitStart == null ? lo : commitStart) + ins.length, t.value.length));\
                t.setSelectionRange(caret, caret);\
            }}\
            globalThis.__obscura_dispatchDomEvent(t, globalThis.__obscura_markTrusted(new InputEvent('input', {{bubbles:true,composed:true,data:ins,inputType:'insertText'}})));\
        }})()",
        text = literal,
    )
}

// Backspace deletes the selected range when there is one, so the common
// "triple-click to select-all, then Backspace to clear" pattern works. With a
// collapsed caret it removes the character before the caret, and with no
// selection tracked it falls back to trimming the last character (legacy).
const BACKSPACE_JS: &str = "(function() {\
    var t = document.activeElement;\
    if (!t || (t.localName !== 'input' && t.localName !== 'textarea')) return;\
    if (t.hasAttribute('readonly')) return;\
    var v = t.value || '';\
    var s = t.selectionStart, e = t.selectionEnd;\
    function backCount(str, p) {\
        if (p >= 2) {\
            var low = str.charCodeAt(p - 1), high = str.charCodeAt(p - 2);\
            if (low >= 0xDC00 && low <= 0xDFFF && high >= 0xD800 && high <= 0xDBFF) return 2;\
        }\
        return 1;\
    }\
    if (s == null) {\
        var n = backCount(v, v.length);\
        globalThis.__obscura_setFieldValue(t, 'value', v.slice(0, v.length - n));\
    } else {\
        s = Math.max(0, Math.min(s, v.length));\
        e = (e == null) ? s : Math.max(0, Math.min(e, v.length));\
        if (s !== e) {\
            var lo = Math.min(s, e), hi = Math.max(s, e);\
            globalThis.__obscura_setFieldValue(t, 'value', v.slice(0, lo) + v.slice(hi));\
            t.setSelectionRange(lo, lo);\
        } else if (s > 0) {\
            var d = backCount(v, s);\
            globalThis.__obscura_setFieldValue(t, 'value', v.slice(0, s - d) + v.slice(s));\
            t.setSelectionRange(s - d, s - d);\
        }\
    }\
    globalThis.__obscura_dispatchDomEvent(t, globalThis.__obscura_markTrusted(new Event('input', {bubbles:true})));\
})()";

const DELETE_JS: &str = "(function() {\
    var t = document.activeElement;\
    if (!t || (t.localName !== 'input' && t.localName !== 'textarea')) return;\
    if (t.hasAttribute('readonly')) return;\
    var v = t.value || '';\
    var s = t.selectionStart, e = t.selectionEnd;\
    if (s == null) return;\
    s = Math.max(0, Math.min(s, v.length));\
    e = (e == null) ? s : Math.max(0, Math.min(e, v.length));\
    var lo = Math.min(s, e), hi = Math.max(s, e);\
    if (lo === hi) hi = Math.min(v.length, hi + 1);\
    if (lo === hi) return;\
    globalThis.__obscura_setFieldValue(t, 'value', v.slice(0, lo) + v.slice(hi));\
    t.setSelectionRange(lo, lo);\
    globalThis.__obscura_dispatchDomEvent(t, globalThis.__obscura_markTrusted(new Event('input', {bubbles:true})));\
})()";

fn mouse_button_code(button: &str) -> u8 {
    match button {
        "middle" => 1,
        "right" => 2,
        "back" => 3,
        "forward" => 4,
        _ => 0,
    }
}

fn mouse_button_mask(button: &str) -> u64 {
    match button {
        "right" => 2,
        "middle" => 4,
        "back" => 8,
        "forward" => 16,
        "none" => 0,
        _ => 1,
    }
}

fn modifier_flags(modifiers: u64) -> (bool, bool, bool, bool) {
    // CDP Input.Modifier: Alt=1, Ctrl=2, Meta=4, Shift=8.
    (
        modifiers & 1 != 0,
        modifiers & 2 != 0,
        modifiers & 4 != 0,
        modifiers & 8 != 0,
    )
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    handle_with_hit_source(method, params, ctx, session_id, false).await
}

pub async fn handle_with_native_hit(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    handle_with_hit_source(method, params, ctx, session_id, true).await
}

async fn handle_with_hit_source(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
    native_hit: bool,
) -> Result<Value, String> {
    match method {
        "dispatchMouseEvent" => {
            let event_type = params.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if !matches!(event_type, "mouseMoved" | "mousePressed" | "mouseReleased" | "mouseWheel") {
                return Ok(json!({}));
            }
            let x = params.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let y = params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let button = params.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let button_code = mouse_button_code(button);
            let buttons = params
                .get("buttons")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(|| mouse_button_mask(button));
            let click_count = params.get("clickCount").and_then(|v| v.as_u64()).unwrap_or(1);
            let modifiers = params.get("modifiers").and_then(|v| v.as_u64()).unwrap_or(0);
            let (alt_key, ctrl_key, meta_key, shift_key) = modifier_flags(modifiers);

            // A release in another document consumes the original press.
            let previous_press = if matches!(event_type, "mousePressed" | "mouseReleased") {
                let Some(page) = ctx.get_session_page(session_id) else { return Ok(json!({})) };
                let id = page.id.clone();
                ctx.pressed_mouse_frames.remove(&id)
            } else { None };
            let previous_hover = if event_type == "mouseMoved" && !ctx.hovered_mouse_frames.is_empty() {
                let Some(page) = ctx.get_session_page(session_id) else { return Ok(json!({})) };
                let id = page.id.clone();
                ctx.hovered_mouse_frames.remove(&id)
            } else { None };
            let Some(page) = ctx.get_session_page_mut(session_id) else { return Ok(json!({})) };
            #[cfg(feature = "render")]
            let mut ancestors = Vec::new();
            #[cfg(not(feature = "render"))]
            let ancestors: Vec<(u32, f64, f64, obscura_dom::NodeId)> = Vec::new();
            #[cfg(feature = "render")]
            let hit = if page.frames.is_empty() { None }
                else { page.js.as_mut().map(|js|
                    js.frame_mouse_target(x, y, (event_type == "mouseMoved").then_some(&mut ancestors))) };
            #[cfg(not(feature = "render"))]
            let hit: Option<(u32, f64, f64, Option<obscura_dom::NodeId>)> = None;
            let (frame, x, y, node) = hit.unwrap_or((0, x, y, None));
            let native_hit = native_hit && event_type != "mouseWheel";
            let target = match (hit, frame, native_hit) {
                (None, _, true) => format!("globalThis.__obscura_deepElementFromPoint({x},{y})"),
                (None, _, false) => format!("globalThis.__obscura_inputElementFromPoint({x},{y})"),
                (Some(_), 0, false) => {
                    let id = node.map_or_else(|| "null".into(), |id| id.raw().to_string());
                    format!("globalThis.__obscura_inputElementFromPoint({x},{y},{id})")
                }
                (Some(_), _, _) => node.map_or_else(|| "null".into(), |id|
                    format!("globalThis.__obscura_wrapNode({})", id.raw())),
            };
            let js = page.js.as_mut().ok_or("No JS runtime")?;
            if let Some(previous) = previous_press.filter(|previous| *previous != frame) {
                if previous == 0 || js.frame_is_active(previous) {
                    js.dispatch_mouse_script(previous, "globalThis.__obscura_mouse_down = null;")?;
                }
            }

            if event_type == "mouseMoved" {
                let movement = |target: &str, x: f64, y: f64, through: bool| {
                    format!(
                        "(function() {{\
                            var target = {target} || document.body;\
                            if (!target) return;\
                            var old = globalThis.__obscura_hover_target || null;\
                            globalThis.__obscura_hover_target = target;\
                            globalThis.__obscura_setHovered({through} ? null : target);\
                            var init = {{bubbles:true,cancelable:true,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:{buttons},detail:0,altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}};\
                            if (old !== target) {{\
                                if (old) globalThis.__obscura_dispatchDomEvent(old, globalThis.__obscura_markTrusted(new MouseEvent('mouseout', Object.assign({{}}, init, {{relatedTarget:target}}))));\
                                globalThis.__obscura_dispatchDomEvent(target, globalThis.__obscura_markTrusted(new MouseEvent('mouseover', Object.assign({{}}, init, {{relatedTarget:old}}))));\
                                globalThis.__obscura_dispatchDomEvent(target, globalThis.__obscura_markTrusted(new MouseEvent('mouseenter', Object.assign({{}}, init, {{bubbles:false,relatedTarget:old}}))));\
                            }}\
                            if (!{through}) globalThis.__obscura_dispatchDomEvent(target, globalThis.__obscura_markTrusted(new MouseEvent('mousemove', init)));\
                        }})()"
                    )
                };
                let previous = previous_hover.as_deref().unwrap_or_default();
                for &old in previous.iter().rev() {
                    if old != frame && !ancestors.iter().any(|(id, ..)| *id == old)
                        && js.frame_is_active(old)
                    {
                        js.dispatch_mouse_script(old, "globalThis.__obscura_hover_target = null; globalThis.__obscura_setHovered(null);")?;
                    }
                }
                // The owner gets boundary events, not the child's mousemove.
                for (index, &(parent, x, y, owner)) in ancestors.iter().enumerate() {
                    let child = ancestors.get(index + 1).map_or(frame, |(id, ..)| *id);
                    if previous.get(index) == Some(&child) { continue; }
                    let owner = format!("globalThis.__obscura_wrapNode({})", owner.raw());
                    js.dispatch_mouse_script(parent, &movement(&owner, x, y, true))?;
                }
                js.dispatch_mouse_script(frame, &movement(&target, x, y, false))?;
                if frame != 0 {
                    let path = ancestors.into_iter().map(|(id, ..)| id)
                        .filter(|id| *id != 0).chain(std::iter::once(frame)).collect();
                    let id = page.id.clone();
                    ctx.hovered_mouse_frames.insert(id, path);
                }
                return Ok(json!({}));
            }

            let code = if event_type == "mousePressed" {
                    format!(
                        "(function() {{\
                            var target = {target} || globalThis.__obscura_click_target || document.activeElement || document.body;\
                            if (!target) return;\
                            globalThis.__obscura_click_target = target;\
                            globalThis.__obscura_mouse_down = {{target:target,button:{button_code},clickCount:{click_count}}};\
                            var previousTarget = globalThis.__obscura_mouse_over_target || null;\
                            if (previousTarget !== target) {{\
                                function ancestry(node) {{ var path=[]; while (node) {{ path.push(node); node=node.parentNode || null; }} return path; }}\
                                function pointerEvent(node,type,bubbles,related) {{ globalThis.__obscura_dispatchDomEvent(node, globalThis.__obscura_markTrusted(new PointerEvent(type, {{bubbles:bubbles,cancelable:bubbles,composed:bubbles,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:{buttons},detail:0,pointerId:1,pointerType:'mouse',isPrimary:true,pressure:{pointer_pressure},relatedTarget:related,altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}))); }}\
                                function mouseEvent(node,type,bubbles,related) {{ globalThis.__obscura_dispatchDomEvent(node, globalThis.__obscura_markTrusted(new MouseEvent(type, {{bubbles:bubbles,cancelable:bubbles,composed:bubbles,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:{buttons},detail:0,relatedTarget:related,altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}))); }}\
                                var oldPath = previousTarget && previousTarget.isConnected ? ancestry(previousTarget) : [];\
                                var newPath = ancestry(target);\
                                var common = newPath.find(function(node) {{ return oldPath.includes(node); }}) || null;\
                                var exited = common ? oldPath.slice(0, oldPath.indexOf(common)) : oldPath;\
                                var entered = common ? newPath.slice(0, newPath.indexOf(common)) : newPath;\
                                if (previousTarget && previousTarget.isConnected) pointerEvent(previousTarget,'pointerout',true,target);\
                                for (var pi=0; pi<exited.length; pi++) pointerEvent(exited[pi],'pointerleave',false,target);\
                                pointerEvent(target,'pointerover',true,previousTarget);\
                                for (var pe=entered.length-1; pe>=0; pe--) pointerEvent(entered[pe],'pointerenter',false,previousTarget);\
                                if (previousTarget && previousTarget.isConnected) mouseEvent(previousTarget,'mouseout',true,target);\
                                for (var mi=0; mi<exited.length; mi++) mouseEvent(exited[mi],'mouseleave',false,target);\
                                mouseEvent(target,'mouseover',true,previousTarget);\
                                for (var me=entered.length-1; me>=0; me--) mouseEvent(entered[me],'mouseenter',false,previousTarget);\
                                globalThis.__obscura_mouse_over_target = target;\
                            }}\
                            var focusTarget = target.closest && target.closest('input,select,textarea,button,a[href],[tabindex],[contenteditable]');\
                            var pointer = globalThis.__obscura_markTrusted(new PointerEvent('pointerdown', {{bubbles:true,cancelable:true,composed:true,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:{buttons},detail:0,pointerId:1,pointerType:'mouse',isPrimary:true,pressure:{pointer_pressure},altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                            globalThis.__obscura_dispatchDomEvent(target, pointer);\
                            var evt = globalThis.__obscura_markTrusted(new MouseEvent('mousedown', {{bubbles:true,cancelable:true,composed:true,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:{buttons},detail:{click_count},altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                            globalThis.__obscura_dispatchDomEvent(target, evt);\
                            if (!evt.defaultPrevented) {{\
                                var focusTarget = globalThis.__obscura_interactiveHost(target) || (target.closest && target.closest('[tabindex]'));\
                                if (focusTarget && !globalThis.__obscura_isDisabled(focusTarget)) focusTarget.focus();\
                                else if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();\
                            }}\
                        }})()",
                        x = x,
                        y = y,
                        button_code = button_code,
                        buttons = buttons,
                        click_count = click_count,
                        alt_key = alt_key,
                        ctrl_key = ctrl_key,
                        meta_key = meta_key,
                        shift_key = shift_key,
                        pointer_pressure = if buttons == 0 { 0.0 } else { 0.5 },
                    )
            } else if event_type == "mouseReleased" {
                let matched_press = previous_press == Some(frame);
                    format!(
                        "(function() {{\
                            var target = {target} || globalThis.__obscura_click_target || document.activeElement || document.body;\
                            if (!target) return;\
                            var down = globalThis.__obscura_mouse_down;\
                            globalThis.__obscura_mouse_down = null;\
                            var pointer = globalThis.__obscura_markTrusted(new PointerEvent('pointerup', {{bubbles:true,cancelable:true,composed:true,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:0,detail:0,pointerId:1,pointerType:'mouse',isPrimary:true,pressure:0,altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                            globalThis.__obscura_dispatchDomEvent(target, pointer);\
                            var evt = globalThis.__obscura_markTrusted(new MouseEvent('mouseup', {{bubbles:true,cancelable:true,composed:true,view:globalThis,clientX:{x},clientY:{y},button:{button_code},buttons:0,detail:{click_count},altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                            globalThis.__obscura_dispatchDomEvent(target, evt);\
                            if (!{matched_press} || !down || down.button !== {button_code} || {button_code} !== 0) return;\
                            var clickTarget = down.target;\
                            while (clickTarget && clickTarget !== target && !(clickTarget.contains && clickTarget.contains(target))) {{\
                                clickTarget = clickTarget.parentElement;\
                            }}\
                            if (!clickTarget) return;\
                            var tag = clickTarget.tagName;\
                            var type = (clickTarget.getAttribute && clickTarget.getAttribute('type') || '').toLowerCase();\
                            if (globalThis.__obscura_isDisabled(clickTarget)) return;\
                            var checkable = tag === 'INPUT' && (type === 'checkbox' || type === 'radio');\
                            var oldChecked = checkable ? globalThis.__obscura_inputChecked(clickTarget) : false;\
                            var oldIndeterminate = checkable ? globalThis.__obscura_inputIndeterminate(clickTarget) : false;\
                            var radioStates = null;\
                            if (checkable && type === 'radio') {{\
                                var radioName = clickTarget.getAttribute('name') || '';\
                                if (radioName) {{\
                                    var candidates = document.querySelectorAll('input');\
                                    radioStates = [];\
                                    for (var ri = 0; ri < candidates.length; ri++) {{\
                                        var radio = candidates[ri];\
                                        if ((radio.getAttribute('type') || '').toLowerCase() !== 'radio' || (radio.getAttribute('name') || '') !== radioName || radio.form !== clickTarget.form) continue;\
                                        radioStates.push([radio, globalThis.__obscura_inputChecked(radio)]);\
                                        if (radio !== clickTarget) globalThis.__obscura_setInputChecked(radio, false);\
                                    }}\
                                }}\
                                globalThis.__obscura_setInputChecked(clickTarget, true);\
                            }} else if (checkable) {{\
                                globalThis.__obscura_setInputChecked(clickTarget, !oldChecked);\
                                globalThis.__obscura_setInputIndeterminate(clickTarget, false);\
                            }}\
                            var click = globalThis.__obscura_markTrusted(new MouseEvent('click', {{bubbles:true,cancelable:true,composed:true,view:globalThis,clientX:{x},clientY:{y},button:0,buttons:0,detail:{click_count},altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                            var cancelled = !globalThis.__obscura_dispatchDomEvent(clickTarget, click);\
                            if (cancelled) {{\
                                if (radioStates) {{\
                                    for (var rr = 0; rr < radioStates.length; rr++) globalThis.__obscura_setInputChecked(radioStates[rr][0], radioStates[rr][1]);\
                                }} else if (checkable) {{ globalThis.__obscura_setInputChecked(clickTarget, oldChecked); globalThis.__obscura_setInputIndeterminate(clickTarget, oldIndeterminate); }}\
                                return;\
                            }}\
                            if ({click_count} === 2) {{\
                                var doubleClick = globalThis.__obscura_markTrusted(new MouseEvent('dblclick', {{bubbles:true,cancelable:true,view:globalThis,clientX:{x},clientY:{y},button:0,buttons:0,detail:2,altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                                globalThis.__obscura_dispatchDomEvent(clickTarget, doubleClick);\
                            }}\
                            if (checkable && globalThis.__obscura_inputChecked(clickTarget) !== oldChecked) {{\
                                try {{ globalThis.__obscura_dispatchDomEvent(clickTarget, globalThis.__obscura_markTrusted(new Event('input', {{bubbles:true}}))); }} catch(e) {{}}\
                                try {{ globalThis.__obscura_dispatchDomEvent(clickTarget, globalThis.__obscura_markTrusted(new Event('change', {{bubbles:true}}))); }} catch(e) {{}}\
                                return;\
                            }}\
                            var labelHost = tag === 'LABEL' ? clickTarget : (clickTarget.closest ? clickTarget.closest('label') : null);\
                            var interactiveHost = globalThis.__obscura_interactiveHost(clickTarget);\
                            if (labelHost && !(interactiveHost && labelHost.contains(interactiveHost))) {{\
                                var ctl = globalThis.__obscura_labeledControl(labelHost);\
                                if (ctl && ctl !== clickTarget && globalThis.__obscura_activateLabel(labelHost, ctl, true)) {{ return; }}\
                            }}\
                            if (globalThis.__obscura_activateSummary(clickTarget)) return;\
                            var link = clickTarget.closest ? clickTarget.closest('a[href]') : null;\
                            if (!link && tag === 'A' && clickTarget.getAttribute('href')) link = clickTarget;\
                            var submitButton = tag === 'BUTTON' ? clickTarget : (clickTarget.closest ? clickTarget.closest('button') : null);\
                            var submitButtonType = submitButton ? ((submitButton.getAttribute('type') || '').toLowerCase()) : '';\
                            if (link) {{\
                                var href = link.getAttribute('href');\
                                if (href && !href.startsWith('javascript:')) {{\
                                    if (href.startsWith('#')) history.pushState(null, '', href);\
                                    else location.assign(href);\
                                }}\
                            }} else if (submitButton && submitButtonType !== 'button' && submitButtonType !== 'reset' && !globalThis.__obscura_isDisabled(submitButton)) {{\
                                var form = submitButton.form;\
                                if (form) {{ try {{ if (typeof form.requestSubmit === 'function') {{ form.requestSubmit(submitButton); }} else {{ form.submit(submitButton); }} }} catch(e) {{}} }}\
                            }} else if (tag === 'INPUT' && (type === 'submit' || type === 'image')) {{\
                                var form2 = clickTarget.form;\
                                if (form2) {{ try {{ if (typeof form2.requestSubmit === 'function') {{ form2.requestSubmit(clickTarget); }} else {{ form2.submit(clickTarget); }} }} catch(e) {{}} }}\
                            }} else if ({click_count} >= 3 && (tag === 'INPUT' || tag === 'TEXTAREA')) {{\
                                var len = clickTarget.value ? clickTarget.value.length : 0;\
                                if (clickTarget.setSelectionRange) clickTarget.setSelectionRange(0, len);\
                                else {{ clickTarget.selectionStart = 0; clickTarget.selectionEnd = len; }}\
                            }}\
                        }})()",
                        x = x,
                        y = y,
                        button_code = button_code,
                        click_count = click_count,
                        alt_key = alt_key,
                        ctrl_key = ctrl_key,
                        meta_key = meta_key,
                        shift_key = shift_key,
                    )
            } else {
                let delta_x = params.get("deltaX").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let delta_y = params.get("deltaY").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    format!(
                        "(function() {{\
                            var target = {target} || document.body || document.documentElement;\
                            if (!target) return;\
                            var wheel = globalThis.__obscura_markTrusted(new WheelEvent('wheel', {{bubbles:true,cancelable:true,view:globalThis,clientX:{x},clientY:{y},deltaX:{delta_x},deltaY:{delta_y},deltaMode:0,altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                            if (!globalThis.__obscura_dispatchDomEvent(target, wheel)) return;\
                            var dx = {delta_x}, dy = {delta_y};\
                            var root = document.scrollingElement || document.documentElement || document.body;\
                            var scrollTarget = null;\
                            var el = target;\
                            while (el && el.nodeType === 1 && el !== root && el !== document.body && el !== document.documentElement) {{\
                                var maxX = Math.max(0, (el.scrollWidth || 0) - (el.clientWidth || 0));\
                                var maxY = Math.max(0, (el.scrollHeight || 0) - (el.clientHeight || 0));\
                                var style = null;\
                                try {{ style = getComputedStyle(el); }} catch (_e) {{}}\
                                var ox = style ? (style.overflowX || style.overflow || '') : '';\
                                var oy = style ? (style.overflowY || style.overflow || '') : '';\
                                var allowX = ox === 'auto' || ox === 'scroll' || ox === 'overlay';\
                                var allowY = oy === 'auto' || oy === 'scroll' || oy === 'overlay';\
                                var consumesX = allowX && ((dx > 0 && el.scrollLeft < maxX) || (dx < 0 && el.scrollLeft > 0));\
                                var consumesY = allowY && ((dy > 0 && el.scrollTop < maxY) || (dy < 0 && el.scrollTop > 0));\
                                if (consumesX || consumesY) {{ scrollTarget = el; break; }}\
                                el = el.parentElement;\
                            }}\
                            if (!scrollTarget) scrollTarget = root;\
                            if (scrollTarget === root && root && typeof root.scrollBy === 'function') {{\
                                var beforeX = root.scrollLeft, beforeY = root.scrollTop;\
                                root.scrollBy(dx, dy);\
                                if (root.scrollLeft !== beforeX || root.scrollTop !== beforeY) setTimeout(function() {{\
                                    try {{ document.dispatchEvent(new Event('scroll', {{bubbles:false}})); }} catch (_e) {{}}\
                                    try {{ globalThis.dispatchEvent(new Event('scroll', {{bubbles:false}})); }} catch (_e) {{}}\
                                }}, 0);\
                            }} else if (scrollTarget && typeof scrollTarget.scrollBy === 'function') scrollTarget.scrollBy(dx, dy);\
                        }})()",
                        x = x,
                        y = y,
                        delta_x = delta_x,
                        delta_y = delta_y,
                        alt_key = alt_key,
                        ctrl_key = ctrl_key,
                        meta_key = meta_key,
                        shift_key = shift_key,
                    )
            };
            js.dispatch_mouse_script(frame, &code)?;
            if event_type == "mousePressed" {
                let id = page.id.clone();
                ctx.pressed_mouse_frames.insert(id, frame);
            } else if event_type == "mouseReleased" {
                // Document navigation runs after the input acknowledgement.
                // Same-document routing still needs a frame notification.
                if !page.has_pending_navigation() && page.sync_virtual_url() {
                    let (frame_id, url) = (page.frame_id.clone(), page.url_string());
                    crate::domains::page::emit_same_document_navigation(ctx, session_id, &frame_id, &url);
                }
            }

            Ok(json!({}))
        }
        // Chrome's Input.insertText: Playwright's fill() focuses the field in
        // page and then types the whole value through this one call (#577).
        "insertText" => {
            let text = params.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(page) = ctx.get_session_page_mut(session_id) {
                // IME commits snapshot the final caret before beforeinput.
                // Keyboard insertion instead follows the handler's selection.
                page.evaluate(&insert_text_js(text, true));
            }
            Ok(json!({}))
        }
        "dispatchKeyEvent" => {
            let event_type = params.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let modifiers = params.get("modifiers").and_then(|v| v.as_u64()).unwrap_or(0);
            let (alt_key, ctrl_key, meta_key, shift_key) = modifier_flags(modifiers);
            let key = params.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let code = params.get("code").and_then(|v| v.as_str()).unwrap_or("");
            let text = params.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let virtual_key_code = params
                .get("windowsVirtualKeyCode")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            if let Some(page) = ctx.get_session_page_mut(session_id) {
                match event_type {
                    "keyDown" | "rawKeyDown" => {
                        let js = format!(
                            "(function() {{\
                                var target = document.activeElement || document.body;\
                                var evt = globalThis.__obscura_markTrusted(new KeyboardEvent('keydown', {{bubbles:true,cancelable:true,key:{key},code:{code},keyCode:{virtual_key_code},which:{virtual_key_code},altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                                return globalThis.__obscura_dispatchDomEvent(target, evt);\
                            }})()",
                            // Escape backslash BEFORE single-quote (as the text
                            // path below does) so a key like "\" — Chrome's
                            // backslash key — doesn't escape the closing quote
                            // and produce a syntax error that drops the event.
                            key = js_str(key),
                            code = js_str(code),
                            virtual_key_code = virtual_key_code,
                        );
                        if page.evaluate(&js).as_bool() == Some(false) {
                            return Ok(json!({}));
                        }

                        if !text.is_empty() && text != "\r" && text != "\n" {
                            page.evaluate(&insert_text_js(text, false));
                        }

                        if key == "Enter" {
                            // In a textarea Enter inserts a newline; in input fields
                            // it submits the containing form. Real Chrome distinguishes
                            // these two and we should too: previously every Enter tried
                            // to submit the nearest form even from a textarea.
                            let js = "(function() {\
                                var target = document.activeElement;\
                                if (!target) return;\
                                globalThis.__obscura_dispatchDomEvent(target, globalThis.__obscura_markTrusted(new KeyboardEvent('keypress', {bubbles:true,key:'Enter',code:'Enter',keyCode:$VK,which:$VK,charCode:$VK,$MODIFIERS})));\
                                if (target.localName === 'textarea') {\
                                    if (target.hasAttribute('readonly')) return;\
                                    var value = target.value || '';\
                                    var start = target.selectionStart, end = target.selectionEnd;\
                                    start = start == null ? value.length : Math.max(0, Math.min(start, value.length));\
                                    end = end == null ? start : Math.max(0, Math.min(end, value.length));\
                                    var lower = Math.min(start, end), upper = Math.max(start, end);\
                                    globalThis.__obscura_setFieldValue(target, 'value', value.slice(0, lower) + '\\n' + value.slice(upper));\
                                    target.setSelectionRange(lower + 1, lower + 1);\
                                    globalThis.__obscura_dispatchDomEvent(target, globalThis.__obscura_markTrusted(new Event('input', {bubbles:true})));\
                                } else {\
                                    var form = target.form;\
                                    if (form) {{ try {{ if (typeof form.requestSubmit === 'function') {{ form.requestSubmit(); }} else {{ form.submit(); }} }} catch(e) {{}} }}\
                                }\
                            })()".replace("$VK", &virtual_key_code.to_string())
                                .replace("$MODIFIERS", &format!("altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}"));
                            page.evaluate(&js);
                        }

                        if key == "Backspace" {
                            page.evaluate(BACKSPACE_JS);
                        }

                        if key == "Delete" {
                            page.evaluate(DELETE_JS);
                        }
                    }
                    "keyUp" => {
                        let js = format!(
                            "(function() {{\
                                var target = document.activeElement || document.body;\
                                var evt = globalThis.__obscura_markTrusted(new KeyboardEvent('keyup', {{bubbles:true,key:{key},code:{code},keyCode:{virtual_key_code},which:{virtual_key_code},altKey:{alt_key},ctrlKey:{ctrl_key},metaKey:{meta_key},shiftKey:{shift_key}}}));\
                                globalThis.__obscura_dispatchDomEvent(target, evt);\
                            }})()",
                            key = js_str(key),
                            code = js_str(code),
                            virtual_key_code = virtual_key_code,
                        );
                        page.evaluate(&js);
                    }
                    "char" => {
                        if !text.is_empty() {
                            page.evaluate(&insert_text_js(text, false));
                            // Pump event loop so Angular change detection picks up the input
                            page.settle(50).await;
                        }
                    }
                    _ => {}
                }
            }

            Ok(json!({}))
        }
        "dispatchTouchEvent" => {
            let kind = params["type"].as_str().ok_or("Missing touch event type")?;
            let points = params["touchPoints"].as_array().ok_or("Expected touchPoints array")?;
            match kind {
                "touchStart" | "touchMove" if (1..=16).contains(&points.len()) => {}
                "touchEnd" | "touchCancel" if points.is_empty() => {}
                _ => return Err("Invalid touch event type or point count".into()),
            }
            let mut ids = Vec::with_capacity(points.len());
            for (index, point) in points.iter().enumerate() {
                if !point["x"].is_number() || !point["y"].is_number() {
                    return Err("Expected numeric touch coordinates".into());
                }
                let id = match point.get("id") {
                    Some(v) => v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or("Invalid touch id")?,
                    None => index as i32,
                };
                if ids.contains(&id) { return Err("Duplicate touch id".into()); }
                ids.push(id);
                for key in ["radiusX","radiusY","rotationAngle","force"] {
                    if point.get(key).is_some_and(|v| !v.is_number()) {
                        return Err(format!("Expected numeric {key}"));
                    }
                }
            }
            let page = ctx.get_session_page_mut(session_id).ok_or("No page for session")?;
            let modifiers = params["modifiers"].as_u64().unwrap_or(0);
            let js = page.js.as_mut().ok_or("No JS runtime")?;
            js.dispatch_touch(kind, points, modifiers)?;
            if let Some((url, reason)) = js.pending_navigation_info() {
                // Report the request before acknowledging the tap. A response may
                // never arrive, and clients need to stop evaluating the old page.
                let frame = page.frame_id.clone();
                ctx.pending_events.push(crate::types::CdpEvent {
                    method: "Page.frameRequestedNavigation".into(),
                    params: json!({"frameId":frame, "url":url, "reason":reason, "disposition":"currentTab"}),
                    session_id: session_id.clone(),
                });
            } else if kind == "touchEnd" && page.sync_virtual_url() {
                let (id, url) = (page.frame_id.clone(), page.url_string());
                crate::domains::page::emit_same_document_navigation(ctx, session_id, &id, &url);
            }
            Ok(json!({}))
        }
        "setIgnoreInputEvents" => Ok(json!({})),
        _ => Err(format!("Unknown Input method: {}", method)),
    }
}

#[cfg(test)]
mod tests {
    use super::js_str;

    #[cfg(feature = "render")]
    #[tokio::test]
    async fn touch_targets_empty_space_and_signals_link_navigation_before_commit() {
        use serde_json::json;
        let mut ctx = super::CdpContext::new();
        let id = ctx.create_page();
        let session = Some(format!("{id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), id);
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.set_touch_points(1);
        page.navigate("about:blank").await.unwrap();
        page.evaluate_script("document.addEventListener('touchstart', e=>{window.hit=e.target===document.body})").unwrap();
        for link in [false, true] {
            if link {
                ctx.get_session_page_mut(&session).unwrap().evaluate_script(
                    r#"document.body.innerHTML='<a href="https://example.org/new" style="display:block;height:100px">Go</a>'"#,
                ).unwrap();
            }
            for cmd in [
                json!({"type":"touchStart","touchPoints":[{"x":40,"y":60}]}),
                json!({"type":"touchEnd","touchPoints":[]}),
            ] {
                super::handle("dispatchTouchEvent", &cmd, &mut ctx, &session).await.unwrap();
            }
            if !link {
                assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate("return hit;"), json!(true));
                assert!(ctx.pending_events.is_empty());
            }
        }
        let event = ctx.pending_events.iter().find(|e| e.method == "Page.frameRequestedNavigation").unwrap();
        assert_eq!(event.session_id, session);
        let page = ctx.get_session_page(&session).unwrap();
        assert_eq!(event.params, json!({"frameId":page.frame_id, "url":"https://example.org/new",
            "reason":"anchorClick", "disposition":"currentTab"}));
        assert_eq!(page.url_string(), "about:blank");
        assert!(page.has_pending_navigation());
    }

    #[cfg(feature = "render")]
    #[tokio::test]
    async fn touch_tap_activates_once_and_honors_cancellation() {
        use serde_json::json;
        let mut ctx = super::CdpContext::new();
        let id = ctx.create_page();
        let session = Some(format!("{id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), id);
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.set_touch_points(1);
        page.navigate("data:text/html,<body style='margin:0'><input type=checkbox style='margin:0;width:60px;height:60px'>").await.unwrap();
        page.evaluate_script(r#"window.box=document.querySelector('input'); window.events=[];
            box.onpointerdown=e=>events.push([e.type,e.pointerType,e.isPrimary]);
            box.ontouchstart=e=>{
              events.push([e.type,e.touches.item(0).target===box,e.changedTouches[0].clientX]);
              if(window.block)e.preventDefault();
            };
            box.ontouchend=e=>events.push([e.type,e.touches.length,e.changedTouches[0].identifier]);
            box.onclick=e=>events.push([e.type,e.pointerType,box.checked]); void 0"#).unwrap();
        let start = json!({"type":"touchStart","touchPoints":[{"x":20,"y":20,"id":7}]});
        for (end, prevent) in [("touchEnd", false), ("touchEnd", true), ("touchCancel", false)] {
            ctx.get_session_page_mut(&session).unwrap().evaluate_script(
                if prevent { "events.length=0; window.block=true" } else { "events.length=0; window.block=false" },
            ).unwrap();
            super::handle("dispatchTouchEvent", &start, &mut ctx, &session).await.unwrap();
            super::handle("dispatchTouchEvent", &json!({"type":end,"touchPoints":[]}), &mut ctx, &session).await.unwrap();
            let page = ctx.get_session_page_mut(&session).unwrap();
            assert_eq!(page.evaluate("return box.checked;"),json!(true));
            if end == "touchEnd" && !prevent {
                assert_eq!(page.evaluate("return events;"),json!([
                    ["pointerdown","touch",true],["touchstart",true,20],["touchend",0,7],["click","touch",true]
                ]));
            } else {
                assert_eq!(page.evaluate("return events.some(e=>e[0]==='click');"), json!(false));
            }
        }
    }

    #[tokio::test]
    #[cfg(feature = "render")]
    async fn touch_contacts_are_released_individually_and_pan_only_when_allowed() {
        use serde_json::json;
        let mut ctx = super::CdpContext::new();
        let id = ctx.create_page();
        let session = Some(format!("{id}-session"));
        ctx.sessions.insert(session.clone().unwrap(), id);
        let page = ctx.get_session_page_mut(&session).unwrap();
        page.set_touch_points(2);
        page.navigate("data:text/html,<!doctype html><main style='height:3000px'></main>").await.unwrap();
        page.evaluate_script(r#"window.counts=[];
            document.ontouchstart=e=>counts.push(e.touches.length);
            document.ontouchend=e=>counts.push(e.touches.length);
            document.addEventListener('touchmove',e=>{if(window.block)e.preventDefault()},{passive:false});"#).unwrap();
        let start = json!({"type":"touchStart","touchPoints":[{"x":30,"y":200,"id":1},{"x":50,"y":150,"id":2}]});
        let end = json!({"type":"touchEnd","touchPoints":[]});
        for cmd in [&start, &end] {
            super::handle("dispatchTouchEvent", cmd, &mut ctx, &session).await.unwrap();
        }
        assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate("return counts;"), json!([1,2,1,0]));
        let one = json!({"type":"touchStart","touchPoints":[{"x":30,"y":200}]});
        let pan = json!({"type":"touchMove","touchPoints":[{"x":30,"y":100}]});
        for prevent in [true, false] {
            ctx.get_session_page_mut(&session).unwrap().evaluate(
                if prevent { "window.block=true" } else { "window.block=false" },
            );
            for cmd in [&one, &pan, &end] {
                super::handle("dispatchTouchEvent", cmd, &mut ctx, &session).await.unwrap();
            }
            assert_eq!(ctx.get_session_page_mut(&session).unwrap().evaluate("return scrollY > 0;"), json!(!prevent));
        }
    }

    // SEC-501 / #819 — key/code are embedded via js_str; it must escape control
    // characters (newline/CR/tab/NUL/U+2028-29), not just backslash and quote,
    // so a control char cannot terminate the literal and drop the event.
    #[test]
    fn js_str_escapes_control_characters() {
        let lit = js_str("a\nb\r\t'c\\d\"e");
        assert!(
            !lit.contains('\n') && !lit.contains('\r') && !lit.contains('\t'),
            "control characters must be escaped, not left raw: {lit:?}"
        );
        // The result must be a valid JS/JSON string literal that round-trips.
        let decoded: String =
            serde_json::from_str(&lit).expect("the literal must be valid JSON");
        assert_eq!(decoded, "a\nb\r\t'c\\d\"e");
    }
}
