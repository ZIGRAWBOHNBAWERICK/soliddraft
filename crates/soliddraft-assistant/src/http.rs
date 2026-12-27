//! Requests to a model service, the same way on the desktop and in the browser.
//!
//! The desktop sends with reqwest; the browser sends with `fetch`, straight from the page to
//! the service. Everything above this file is one piece of `async` code, which [`run`] drives
//! on a thread of its own on the desktop, and beside the interface in the browser. Dropping
//! that code closes its connection, which is how [`Stop`](crate::stop::Stop) ends a request.

use crate::key::ApiKey;
use crate::service::{Place, in_the_open};
use std::fmt;
use std::time::Duration;

/// The longest a streamed answer may take. Long turns stream for minutes.
const ANSWER: Duration = Duration::from_secs(20 * 60);
/// The longest a list or another short answer may take.
const SHORT: Duration = Duration::from_secs(30);

/// Why a request got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Nothing answered in time, or the connection broke.
    Unreachable(String),
    /// The other side did not prove who it is, so nothing was said to it.
    Untrusted(String),
    /// It was never sent. The words say why, for the person.
    Unsent(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Failure::Unreachable(why) | Failure::Untrusted(why) | Failure::Unsent(why)) = self;
        f.write_str(why)
    }
}

/// Said instead of sending a key that anyone on the way could read.
pub(crate) const UNENCRYPTED: &str = "This address starts with http://, so anyone on the way could read the key. Use an address that starts with https://.";

/// Every request passes here before it leaves.
fn may_leave(request: &HttpRequest) -> Result<(), Failure> {
    if request.key.is_some() && in_the_open(&request.url) == Some(Place::Internet) {
        return Err(Failure::Unsent(UNENCRYPTED.into()));
    }
    crate::live::check(&request.url).map_err(Failure::Unsent)
}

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
    /// The longest the whole of it may take.
    pub limit: Duration,
    /// Whether it goes to the site the page came from, with the visitor's login there. A
    /// service never sees the site's cookies.
    pub own_site: bool,
}

impl HttpRequest {
    /// A `GET`.
    pub fn get(url: String) -> Self {
        Self { method: "GET", url, headers: Vec::new(), key: None, body: None, limit: SHORT, own_site: false }
    }

    /// A `POST` of JSON, answered with an event stream.
    pub fn post(url: String, body: String) -> Self {
        let headers = vec![("content-type", "application/json".into()), ("accept", "text/event-stream".into())];
        Self { method: "POST", url, headers, key: None, body: Some(body), limit: ANSWER, own_site: false }
    }

    /// A `POST` of JSON to the site the page came from.
    pub fn to_own_site(path: String, body: String) -> Self {
        Self { own_site: true, ..Self::post(path, body) }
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
    aside(move || finish(work()));
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(work());
}

/// Runs work that blocks on a thread of its own.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn aside(work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name("assistant-request".into())
        .spawn(work)
        .expect("spawn the assistant request thread");
}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{Response, finish, open, pause};
#[cfg(target_arch = "wasm32")]
pub use page::{Response, open, pause};

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use super::{Failure, HttpRequest, may_leave};
    use std::error::Error;
    use std::sync::{LazyLock, OnceLock};
    use std::time::Duration;
    use tokio::runtime::{Builder, Runtime};

    /// What the app calls itself to a service. OpenCode asks clients to give their own name.
    const AGENT: &str = concat!("SolidDraft/", env!("CARGO_PKG_VERSION"));

    /// Watches the connections of every request; the requests themselves run where they are asked.
    static NETWORK: LazyLock<Runtime> = LazyLock::new(|| {
        Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("assistant-network")
            .enable_all()
            .build()
            .expect("start the assistant's network thread")
    });

    /// Runs request code to its end on this thread.
    pub fn finish<T>(work: impl Future<Output = T>) -> T {
        NETWORK.block_on(work)
    }

    /// Waits.
    pub async fn pause(ms: u32) {
        tokio::time::sleep(Duration::from_millis(ms.into())).await;
    }

    fn client(local: bool) -> Result<reqwest::Client, String> {
        static CLIENTS: [OnceLock<Result<reqwest::Client, String>>; 2] = [OnceLock::new(), OnceLock::new()];
        CLIENTS[usize::from(local)]
            .get_or_init(|| {
                let builder = reqwest::Client::builder()
                    .user_agent(AGENT)
                    .connect_timeout(Duration::from_secs(30))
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
        body: reqwest::Response,
    }

    /// What went wrong, without the address, down to its first cause.
    fn failure(error: reqwest::Error) -> Failure {
        let error = error.without_url();
        let mut said = error.to_string();
        let mut cause = error.source();
        while let Some(why) = cause {
            said = format!("{said}: {why}");
            cause = why.source();
        }
        // The certificate is what a wrong clock, or a machine in the middle, breaks.
        let untrusted = error.is_connect() && said.to_lowercase().contains("certificate");
        if untrusted { Failure::Untrusted(said) } else { Failure::Unreachable(said) }
    }

    /// Sends a request and returns once the answer starts.
    pub async fn open(request: &HttpRequest) -> Result<Response, Failure> {
        may_leave(request)?;
        use reqwest::header::{HeaderName, HeaderValue};
        let method = if request.method == "POST" { reqwest::Method::POST } else { reqwest::Method::GET };
        let client = client(crate::service::is_local(&request.url)).map_err(Failure::Unsent)?;
        let mut builder = client.request(method, &request.url).timeout(request.limit);
        for (name, value) in &request.headers {
            builder = builder.header(*name, value);
        }
        if let Some((name, before, key)) = &request.key {
            let mut value = HeaderValue::from_str(&format!("{before}{}", key.expose()))
                .map_err(|_| Failure::Unsent("The key holds characters a key cannot have.".into()))?;
            value.set_sensitive(true);
            builder = builder.header(HeaderName::from_static(name), value);
        }
        if let Some(body) = &request.body {
            builder = builder.body(body.clone());
        }
        let body = builder.send().await.map_err(failure)?;
        Ok(Response { status: body.status().as_u16(), body })
    }

    impl Response {
        /// The next bytes; `None` at the end.
        pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, Failure> {
            Ok(self.body.chunk().await.map_err(failure)?.map(|bytes| bytes.to_vec()))
        }

        /// The rest of the body as text.
        pub async fn text(self) -> Result<String, Failure> {
            self.body.text().await.map_err(failure)
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod page {
    use super::{Failure, HttpRequest, may_leave};
    use wasm_bindgen::prelude::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    fn window() -> Result<web_sys::Window, Failure> {
        web_sys::window().ok_or_else(|| Failure::Unsent("no browser window".into()))
    }

    /// A page is told only that a request failed, whatever the reason.
    fn js(value: JsValue) -> Failure {
        let message = js_sys::Reflect::get(&value, &"message".into()).ok().and_then(|m| m.as_string());
        let said = message.or_else(|| value.as_string());
        Failure::Unreachable(said.unwrap_or_else(|| "the browser stopped the request".into()))
    }

    /// Ends a request that takes longer than it may.
    struct Timer {
        id: i32,
        _ring: Closure<dyn FnMut()>,
    }

    impl Timer {
        fn new(request: &HttpRequest, abort: &web_sys::AbortController) -> Result<Self, Failure> {
            let abort = abort.clone();
            let ring = Closure::<dyn FnMut()>::new(move || abort.abort());
            let ms = i32::try_from(request.limit.as_millis()).unwrap_or(i32::MAX);
            let call = ring.as_ref().unchecked_ref();
            let id = window()?.set_timeout_with_callback_and_timeout_and_arguments_0(call, ms).map_err(js)?;
            Ok(Self { id, _ring: ring })
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            if let Ok(window) = window() {
                window.clear_timeout_with_handle(self.id);
            }
        }
    }

    /// Ends the request when the code that waits for it is dropped.
    struct Abort(web_sys::AbortController);

    impl Drop for Abort {
        fn drop(&mut self) {
            self.0.abort();
        }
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
        _abort: Abort,
        _timer: Timer,
    }

    /// Sends a request and returns once the answer starts.
    pub async fn open(request: &HttpRequest) -> Result<Response, Failure> {
        may_leave(request)?;
        let abort = Abort(web_sys::AbortController::new().map_err(js)?);
        let timer = Timer::new(request, &abort.0)?;
        let headers = web_sys::Headers::new().map_err(js)?;
        for (name, value) in &request.headers {
            headers.set(name, value).map_err(js)?;
        }
        if let Some((name, before, key)) = &request.key {
            headers
                .set(name, &format!("{before}{}", key.expose()))
                .map_err(|_| Failure::Unsent("The key holds characters a key cannot have.".into()))?;
        }
        let init = web_sys::RequestInit::new();
        init.set_method(request.method);
        init.set_headers(&headers);
        init.set_signal(Some(&abort.0.signal()));
        if request.own_site {
            init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        } else {
            // A key goes to the service it was given for and nowhere a reply points to. The
            // service needs neither this site's cookies nor its address.
            init.set_redirect(web_sys::RequestRedirect::Error);
            init.set_credentials(web_sys::RequestCredentials::Omit);
            init.set_referrer_policy(web_sys::ReferrerPolicy::NoReferrer);
        }
        init.set_cache(web_sys::RequestCache::NoStore);
        if let Some(body) = &request.body {
            init.set_body(&JsValue::from_str(body));
        }
        let answer = JsFuture::from(window()?.fetch_with_str_and_init(&request.url, &init)).await.map_err(js)?;
        let answer: web_sys::Response = answer.unchecked_into();
        let reader = answer.body().map(|body| body.get_reader().unchecked_into());
        Ok(Response { status: answer.status(), reader, _abort: abort, _timer: timer })
    }

    impl Response {
        /// The next bytes; `None` at the end.
        pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, Failure> {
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
        pub async fn text(mut self) -> Result<String, Failure> {
            let mut all = Vec::new();
            while let Some(bytes) = self.chunk().await? {
                all.extend(bytes);
            }
            Ok(String::from_utf8_lossy(&all).into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_site_s_own_ai_gets_the_visitor_s_login() {
        assert!(HttpRequest::to_own_site("api/assistant".into(), "{}".into()).own_site);
        assert!(!HttpRequest::post("https://api.openai.com/v1/responses".into(), "{}".into()).own_site);
        assert!(!HttpRequest::get("https://api.openai.com/v1/models".into()).own_site);
    }
}
