//! Pages of the web, for toolkits that share [`Core`].

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use super::{Core, Native};
use crate::dialog::Answer;
use crate::remote::{
    Capabilities, Page, Partition, Proxy, Remote, RemoteEvent, Rules, Step, Store, Verdict,
};
use crate::site::SiteData;
use crate::{Error, Event, Result, ViewRef};

impl<N: Native> Core<N> {
    /// The page of the web in a view, if it shows one.
    pub fn page_of(&self, view: ViewRef) -> Option<Rc<Page>> {
        self.view(view).ok()?.1.remote.clone()
    }

    /// A webview of the app itself. Its profile is not that of a page of the
    /// web.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn own_webview(&self) -> Option<N::Webview> {
        let windows: Vec<_> = self.windows.borrow().values().cloned().collect();
        let mut views = windows.iter().flat_map(|w| w.views());
        views.find_map(|v| v.webview().filter(|_| v.remote.is_none()))
    }

    pub fn tell(&self, view: ViewRef, event: RemoteEvent) {
        self.emit(Event::Remote { view, event });
    }

    /// The live webviews of a partition.
    pub fn webviews_in(&self, store: &Rc<Store>) -> Vec<(N::Webview, Rc<Page>)> {
        let windows: Vec<_> = self.windows.borrow().values().cloned().collect();
        let views = windows.iter().flat_map(|w| w.views());
        views
            .filter_map(|v| {
                let page = v.remote.clone()?;
                let own = Rc::ptr_eq(&page.store, store);
                own.then(|| Some((v.webview()?, page))).flatten()
            })
            .collect()
    }

    /// Whether a navigation of a whole page of the web goes on. When it does
    /// not, the app hears of it, and what takes its place is on its way.
    pub fn judge(
        &self,
        view: ViewRef,
        url: &str,
        method: &str,
        opens: bool,
        has: impl FnOnce(&BTreeMap<String, String>) -> bool,
    ) -> bool {
        let Some(page) = self.page_of(view) else {
            return false;
        };
        match page.step(url, method, opens, has) {
            Step::Go => true,
            Step::Stop(event) => {
                self.tell(view, event);
                false
            }
            Step::Load { told, url, headers } => {
                if let Some(event) = told {
                    self.tell(view, event);
                }
                // Not from inside the engine's callback.
                self.handle.post(move |_| {
                    let core = N::current();
                    let webview = core.view(view).ok().and_then(|(_, v)| v.webview());
                    if let Some(webview) = webview {
                        core.native.load_with(&webview, &url, &headers);
                    }
                });
                false
            }
        }
    }

    /// The same for a frame inside of a page. Documents that the page made
    /// itself are its own business, and a frame never opens the browser.
    pub fn judge_frame(&self, view: ViewRef, url: &str) -> bool {
        let Some(page) = self.page_of(view) else {
            return false;
        };
        let scheme = url.split(':').next().unwrap_or_default();
        let made = ["about", "data", "blob"];
        if made.iter().any(|s| s.eq_ignore_ascii_case(scheme))
            || page.policy.decide(url) == Verdict::Allow
        {
            return true;
        }
        let (url, verdict) = (url.to_owned(), Verdict::Block);
        self.tell(view, RemoteEvent::Blocked { url, verdict });
        false
    }

    /// The document that runs now.
    pub fn page_committed(&self, view: ViewRef, url: &str) {
        if let Some(page) = self.page_of(view) {
            page.commit(url);
        }
    }

    /// A page said something. `origin` is what the engine knows of it.
    pub fn page_said(&self, view: ViewRef, text: &str, origin: &str) {
        let Some(page) = self.page_of(view) else {
            return;
        };
        match page.message(text, origin) {
            Some(event) => self.tell(view, event),
            None => eprintln!("krate: a message of a page in view {view} was dropped"),
        }
    }

    pub(super) fn open_remote(&self, page: &Page, webview: &N::Webview) {
        self.native
            .load_with(webview, &page.first(), &BTreeMap::new());
    }
}

impl<N: Native> Remote for Core<N> {
    fn capabilities(&self) -> Capabilities {
        self.native.capabilities()
    }

    fn post(&self, view: ViewRef, to: &str, message: &str) -> Result<()> {
        let (_, v, webview) = self.shown(view)?;
        let page = v.remote.as_ref().ok_or(Error::Closed)?;
        self.native.run(&webview, &page.delivery(to, message)?);
        Ok(())
    }

    fn set_rules(&self, p: &Partition, rules: Rules, answer: Answer<Result<()>>) -> Result<()> {
        self.native.set_rules(&self.stores.get(p), rules, answer)
    }

    fn set_user_agent(&self, p: &Partition, agent: &str) -> Result<()> {
        let store = self.stores.get(p);
        store.agent.replace(agent.to_owned());
        for (webview, page) in self.webviews_in(&store) {
            self.native.set_agent(&webview, &page.agent());
        }
        Ok(())
    }

    fn set_proxy(&self, p: &Partition, proxy: Proxy) -> Result<()> {
        self.native.set_proxy(&self.stores.get(p), proxy)
    }

    fn set_client_certificate(&self, _: &Partition, _: &str, _: &Path, _: &Path) -> Result<()> {
        Err(Error::Unsupported(
            "a client certificate from a file (this system has a store of its own)".into(),
        ))
    }

    fn clear_partition(
        &self,
        p: &Partition,
        what: SiteData,
        answer: Answer<Result<()>>,
    ) -> Result<()> {
        self.native
            .clear_partition(&self.stores.get(p), what, answer)
    }
}
