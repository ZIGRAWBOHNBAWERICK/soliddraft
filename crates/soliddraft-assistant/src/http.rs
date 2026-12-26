//! Requests to a model service, the same way on the desktop and in the browser.
//!
//! The desktop sends with reqwest, which blocks its own thread; the browser sends with
//! `fetch`, straight from the page to the service. Everything above this file is one piece
//! of `async` code: on the desktop its waits are over at once, so [`run`] drives it on a
//! thread, and in the browser it runs beside the interface.

use crate::key::ApiKey;

/// One request. The key is kept apart from the other headers, so nothing prints it.
#[derive(Clone, Debug)]
pub struct HttpRequest {
    /// `GET` or `POST`.
    pub method: &'static str,
    /// Where it goes.
    pub url: String,
    /// Headers other than the key.
    pub headers: Vec<(&'static str, String)>,
    /// The header that carries the key, what goes before the key in it, and the key.
    pub key: Option<(&'static str, &'static str, ApiKey)>,
    /// The JSON body of a `POST`.
    pub body: Option<String>,
}

impl HttpRequest {
    /// A `GET`.
    pub fn get(url: String) -> Self {
        Self { method: "GET", url, headers: Vec::new(), key: None, body: None }
    }

    /// A `POST` of JSON, answered with an event stream.
    pub fn post(url: String, body: String) -> Self {
        let headers = vec![("content-type", "application/json".into()), ("accept", "text/event-stream".into())];
        Self { method: "POST", url, headers, key: None, body: Some(body) }
    }
}

/// Runs `work` beside the interface: on its own thread, or in the browser on the page's
/// own queue.
pub fn run<W, F>(work: W)
where
    W: FnOnce() -> F + Send + 'static,
    F: Future<Output = ()> + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new()
        .name("assistant-request".into())
        .spawn(move || finish(work()))
        .expect("spawn the assistant request thread");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(work());
}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{Response, finish, open, pause};
#[cfg(target_arch = "wasm32")]
pub use page::{Response, open, pause};

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use super::HttpRequest;
    use std::io::Read;
    use std::sync::OnceLock;
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    /// What the app calls itself to a service. OpenCode asks clients to give their own name.
    const AGENT: &str = concat!("SolidDraft/", env!("CARGO_PKG_VERSION"));

    /// Runs desktop request code to its end. Its waits block, so it never has to be asked twice.
    pub fn finish<T>(work: impl Future<Output = T>) -> T {
        let mut work = std::pin::pin!(work);
        match work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => unreachable!("desktop requests block instead of waiting"),
        }
    }

    /// Waits.
    pub async fn pause(ms: u32) {
        std::thread::sleep(Duration::from_millis(ms.into()));
    }

    fn client(local: bool) -> Result<reqwest::blocking::Client, String> {
        static CLIENTS: [OnceLock<Result<reqwest::blocking::Client, String>>; 2] = [OnceLock::new(), OnceLock::new()];
        CLIENTS[usize::from(local)]
            .get_or_init(|| {
                let builder = reqwest::blocking::Client::builder()
                    .user_agent(AGENT)
                    .connect_timeout(Duration::from_secs(30))
                    // Long turns stream for minutes; the stream itself is the progress signal.
                    .timeout(Duration::from_secs(20 * 60))
                    // A key goes to the service it was given for and nowhere a reply points to.
                    .redirect(reqwest::redirect::Policy::none());
                let builder = if local { builder.no_proxy() } else { builder };
                builder.build().map_err(|e| e.to_string())
            })
            .clone()
    }

    /// An answer whose body is still arriving.
    pub struct Response {
        /// The HTTP status.
        pub status: u16,
        body: reqwest::blocking::Response,
    }

    /// Sends a request and returns once the answer starts.
    pub async fn open(request: &HttpRequest) -> Result<Response, String> {
        crate::live::check(&request.url)?;
        use reqwest::header::{HeaderName, HeaderValue};
        let method = if request.method == "POST" { reqwest::Method::POST } else { reqwest::Method::GET };
        let mut builder = client(crate::service::is_local(&request.url))?.request(method, &request.url);
        for (name, value) in &request.headers {
            builder = builder.header(*name, value);
        }
        if let Some((name, before, key)) = &request.key {
            let mut value = HeaderValue::from_str(&format!("{before}{}", key.expose()))
                .map_err(|_| "the key holds characters a key cannot have".to_owned())?;
            value.set_sensitive(true);
            builder = builder.header(HeaderName::from_static(name), value);
        }
        if let Some(body) = &request.body {
            builder = builder.body(body.clone());
        }
        let body = builder.send().map_err(|e| e.without_url().to_string())?;
        Ok(Response { status: body.status().as_u16(), body })
    }

    impl Response {
        /// The next bytes; `None` at the end.
        pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            let mut bytes = vec![0; 16 * 1024];
            loop {
                match self.body.read(&mut bytes) {
                    Ok(0) => return Ok(None),
                    Ok(n) => {
                        bytes.truncate(n);
                        return Ok(Some(bytes));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }

        /// The rest of the body as text.
        pub async fn text(self) -> Result<String, String> {
            self.body.text().map_err(|e| e.without_url().to_string())
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod page {
    use super::HttpRequest;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    fn window() -> Result<web_sys::Window, String> {
        web_sys::window().ok_or_else(|| "no browser window".to_owned())
    }

    fn js(value: JsValue) -> String {
        let message = js_sys::Reflect::get(&value, &"message".into()).ok().and_then(|m| m.as_string());
        message.or_else(|| value.as_string()).unwrap_or_else(|| "the browser stopped the request".into())
    }

    /// Waits without holding the page.
    pub async fn pause(ms: u32) {
        let Ok(window) = window() else { return };
        let timer = js_sys::Promise::new(&mut |done, _| {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&done, ms as i32);
        });
        let _ = JsFuture::from(timer).await;
    }

    /// An answer whose body is still arriving. Dropping it stops the request.
    pub struct Response {
        /// The HTTP status.
        pub status: u16,
        reader: Option<web_sys::ReadableStreamDefaultReader>,
        abort: web_sys::AbortController,
    }

    impl Drop for Response {
        fn drop(&mut self) {
            self.abort.abort();
        }
    }

    /// Sends a request and returns once the answer starts.
    pub async fn open(request: &HttpRequest) -> Result<Response, String> {
        crate::live::check(&request.url)?;
        let abort = web_sys::AbortController::new().map_err(js)?;
        let headers = web_sys::Headers::new().map_err(js)?;
        for (name, value) in &request.headers {
            headers.set(name, value).map_err(js)?;
        }
        if let Some((name, before, key)) = &request.key {
            headers
                .set(name, &format!("{before}{}", key.expose()))
                .map_err(|_| "the key holds characters a key cannot have".to_owned())?;
        }
        let init = web_sys::RequestInit::new();
        init.set_method(request.method);
        init.set_headers(&headers);
        init.set_signal(Some(&abort.signal()));
        // A key goes to the service it was given for and nowhere a reply points to. The
        // service needs neither this site's cookies nor its address.
        init.set_redirect(web_sys::RequestRedirect::Error);
        init.set_credentials(web_sys::RequestCredentials::Omit);
        init.set_referrer_policy(web_sys::ReferrerPolicy::NoReferrer);
        init.set_cache(web_sys::RequestCache::NoStore);
        if let Some(body) = &request.body {
            init.set_body(&JsValue::from_str(body));
        }
        let answer = JsFuture::from(window()?.fetch_with_str_and_init(&request.url, &init)).await.map_err(js)?;
        let answer: web_sys::Response = answer.unchecked_into();
        let reader = answer.body().map(|body| body.get_reader().unchecked_into());
        Ok(Response { status: answer.status(), reader, abort })
    }

    impl Response {
        /// The next bytes; `None` at the end.
        pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            let Some(reader) = &self.reader else { return Ok(None) };
            let part = JsFuture::from(reader.read()).await.map_err(js)?;
            let done = js_sys::Reflect::get(&part, &"done".into()).ok().and_then(|d| d.as_bool()).unwrap_or(true);
            if done {
                return Ok(None);
            }
            let bytes: js_sys::Uint8Array = js_sys::Reflect::get(&part, &"value".into()).map_err(js)?.unchecked_into();
            Ok(Some(bytes.to_vec()))
        }

        /// The rest of the body as text.
        pub async fn text(mut self) -> Result<String, String> {
            let mut all = Vec::new();
            while let Some(bytes) = self.chunk().await? {
                all.extend(bytes);
            }
            Ok(String::from_utf8_lossy(&all).into_owned())
        }
    }
}
