//! One live page of a [`Browser`]: what a test does on it and waits for.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Browser, CLOSED, WAIT};
use crate::{fail, must};

/// A live page. Every wait ends after [`WAIT`] with the document in the
/// failure.
pub struct Page<'a> {
    pub(super) browser: &'a Browser,
    pub(super) session: String,
    pub(super) target: String,
}

impl<'a> Page<'a> {
    /// The tab this page opened, waited for.
    pub fn popup(&self) -> Page<'a> {
        let until = Instant::now() + WAIT;
        loop {
            if let Some(target) = self.browser.opened_by(&self.target) {
                return self.browser.attach(&target);
            }
            if Instant::now() > until {
                let shown = self.try_eval("document.body.innerText");
                fail(format!(
                    "no tab opened; errors: {:?}; page: {shown:?}",
                    self.console_errors()
                ));
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    /// Waits until the tabs this page opened are closed.
    pub fn wait_popup_closed(&self) {
        let until = Instant::now() + WAIT;
        while self.browser.opened_by(&self.target).is_some() {
            if Instant::now() > until {
                fail("the tab stays open");
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    pub(super) fn call(&self, method: &str, params: Value) -> Value {
        self.browser.call(Some(&self.session), method, params)
    }

    /// The value of the JavaScript `expression`, awaited when it is a
    /// promise. Err while the page cannot be asked or the expression threw.
    fn try_eval(&self, expression: &str) -> Result<Value, String> {
        let mut result = self.browser.try_call(
            Some(&self.session),
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
        )?;
        if let Some(thrown) = result.get("exceptionDetails") {
            return Err(thrown.to_string());
        }
        Ok(result["result"]["value"].take())
    }

    /// The value of the JavaScript `expression`.
    pub fn eval(&self, expression: &str) -> Value {
        must(self.try_eval(expression), expression)
    }

    /// Sets the viewport of this page, 1280x800 at first.
    pub fn resize(&self, width: u32, height: u32) {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": 1, "mobile": false}),
        );
    }

    /// Loads `url` and waits for its load event.
    pub fn goto(&self, url: &str) {
        let done = self.call("Page.navigate", json!({"url": url}));
        if let Some(error) = done["errorText"].as_str() {
            fail(format!("{url}: {error}"));
        }
        self.wait_until("location.href !== 'about:blank' && document.readyState === 'complete'");
    }

    /// Waits until the JavaScript `condition` is true.
    pub fn wait_until(&self, condition: &str) {
        let until = Instant::now() + WAIT;
        while self.try_eval(&format!("Boolean({condition})")) != Ok(json!(true)) {
            if Instant::now() > until {
                let body = self.try_eval("location.href + '\\n' + document.body.outerHTML");
                fail(format!(
                    "waited for {condition}; errors: {:?}; page: {}",
                    self.console_errors(),
                    body.ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                ));
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    /// Waits until an element matches `selector`.
    pub fn wait_for(&self, selector: &str) {
        self.wait_until(&format!("document.querySelector({})", quoted(selector)));
    }

    /// The text of the first element that matches `selector`, waited for.
    pub fn text(&self, selector: &str) -> String {
        self.wait_for(selector);
        let text = self.eval(&format!(
            "document.querySelector({}).textContent",
            quoted(selector)
        ));
        text.as_str().unwrap_or_default().to_owned()
    }

    /// Clicks the control of the action `action_id` with the mouse.
    pub fn click(&self, action_id: &str) {
        self.click_on(&format!("[data-action=\"{action_id}\"]"));
    }

    /// Clicks the first visible, enabled element that matches `selector`
    /// with the mouse, at its centre.
    pub fn click_on(&self, selector: &str) {
        let at = self.press_on(selector);
        // The click may close the page.
        match self.mouse("mouseReleased", at) {
            Err(e) if e != CLOSED => fail(format!("click on {selector}, mouseReleased: {e}")),
            _ => {}
        }
    }

    /// Lets go of the mouse button [`Page::press_on`] pressed, at `at`.
    pub fn release(&self, at: (f64, f64)) {
        must(self.mouse("mouseReleased", at), "mouseReleased");
    }

    fn mouse(&self, kind: &str, (x, y): (f64, f64)) -> Result<Value, String> {
        self.browser.try_call(
            Some(&self.session),
            "Input.dispatchMouseEvent",
            json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}),
        )
    }

    /// Presses the mouse button on the first visible, enabled element that
    /// matches `selector`, at its centre, and holds it. Returns where.
    pub fn press_on(&self, selector: &str) -> (f64, f64) {
        let at = format!(
            "(() => {{ const n = [...document.querySelectorAll({})].find((n) => !n.disabled
               && !n.closest('[hidden], [inert]') && n.getBoundingClientRect().width > 0);
               if (!n) return null; n.scrollIntoView({{ block: 'center' }});
               const r = n.getBoundingClientRect();
               const x = r.left + r.width / 2, y = r.top + r.height / 2;
               return n.contains(document.elementFromPoint(x, y)) ? [x, y] : null; }})()",
            quoted(selector)
        );
        // Chromium drops mouse input on a page that has painted no frame,
        // and a page that redraws may move the element: its place is read
        // two frames after it appeared, and again while it moves.
        let until = Instant::now() + WAIT;
        let (x, y) = loop {
            self.wait_until(&format!("{at} !== null"));
            let point = self.eval(&format!(
                "new Promise((done) => requestAnimationFrame(() =>
                   requestAnimationFrame(() => done({at}))))"
            ));
            if let (Some(x), Some(y)) = (point[0].as_f64(), point[1].as_f64()) {
                break (x, y);
            }
            if Instant::now() > until {
                fail(format!("{selector} keeps moving"));
            }
        };
        for kind in ["mouseMoved", "mousePressed"] {
            if let Err(e) = self.mouse(kind, (x, y)) {
                fail(format!("click on {selector}, {kind}: {e}"));
            }
        }
        (x, y)
    }

    /// Sets the field `selector` to `value`, with its input and change
    /// events.
    pub fn fill(&self, selector: &str, value: &str) {
        self.wait_for(selector);
        self.eval(&format!(
            "(() => {{ const n = document.querySelector({}); n.focus(); n.value = {};
               n.dispatchEvent(new Event('input', {{ bubbles: true }}));
               n.dispatchEvent(new Event('change', {{ bubbles: true }})); }})()",
            quoted(selector),
            quoted(value)
        ));
    }

    /// Presses and releases `key`: an arrow, `Enter`, `Escape` or a space.
    pub fn press(&self, key: &str) {
        self.key(key, true);
        self.key(key, false);
    }

    /// Presses `key` down, or lets go of it.
    pub fn key(&self, key: &str, down: bool) {
        let (code, text) = match key {
            "ArrowLeft" => (37, ""),
            "ArrowUp" => (38, ""),
            "ArrowRight" => (39, ""),
            "ArrowDown" => (40, ""),
            "Enter" => (13, "\r"),
            "Escape" => (27, ""),
            " " => (32, " "),
            other => fail(format!("unknown key {other}")),
        };
        let kind = match (down, text) {
            (false, _) => "keyUp",
            (true, "") => "rawKeyDown",
            (true, _) => "keyDown",
        };
        self.call(
            "Input.dispatchKeyEvent",
            json!({"type": kind, "key": key, "code": key, "text": text,
                "windowsVirtualKeyCode": code}),
        );
    }

    /// Script errors, `console.error` calls and failed loads of this page
    /// so far.
    pub fn console_errors(&self) -> Vec<String> {
        // A round trip brings in the events queued before it.
        let _ = self.try_eval("0");
        self.browser
            .errors
            .borrow()
            .iter()
            .filter(|(session, _)| *session == self.session)
            .map(|(_, line)| line.clone())
            .collect()
    }

    /// Writes the visible part of the page to `path` as a PNG.
    pub fn screenshot(&self, path: &Path) {
        let shot = self.call("Page.captureScreenshot", json!({"format": "png"}));
        let data = shot["data"].as_str().unwrap_or_default();
        must(std::fs::write(path, base64(data)), "write the screenshot");
    }
}

/// `text` as a JavaScript string literal.
fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

fn base64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0u32);
    for byte in text.bytes() {
        let six = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(six);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_base64_decodes_every_padding() {
        for (text, plain) in [
            ("", ""),
            ("YQ==", "a"),
            ("YWI=", "ab"),
            ("YWJjZA==", "abcd"),
        ] {
            assert_eq!(base64(text), plain.as_bytes(), "{text}");
        }
        assert_eq!(base64("+/8="), [0xfb, 0xff]);
    }
}
