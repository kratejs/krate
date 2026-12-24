//! A page on compiled scripts, as the renderer drives it: `Logic` over a `Vm`.

use crate::heap::{Running, Vm};
use crate::rt::ModInfo;
use krate_logic_abi::{Host, Logic, Node};
use std::cell::RefCell;

/// What the build writes about an app: all modules, and the scripts of each
/// page in the order they run.
pub struct Site {
    pub modules: &'static [&'static ModInfo],
    pub pages: &'static [(&'static str, &'static [&'static ModInfo])],
    /// The inline scripts, by the hash of their text.
    pub inline: &'static [(u64, &'static ModInfo)],
}

pub struct Page {
    vm: RefCell<Vm>,
    site: &'static Site,
    running: Running,
}

impl Page {
    pub fn new(host: Box<dyn Host>, site: &'static Site) -> Self {
        let mut vm = Vm::new();
        vm.enter(|cx| {
            cx.open(host, site.modules);
            cx.know(site);
        });
        Page {
            vm: RefCell::new(vm),
            site,
            running: Running::default(),
        }
    }

    /// Runs `f` in the realm, then collects when it is worth it.
    pub fn with<R>(&self, f: impl for<'g> FnOnce(crate::Cx<'g>) -> R) -> R {
        let mut vm = self.vm.borrow_mut();
        let r = self.running.enter(&mut vm, f);
        // Nothing else reads them, and they are kept until then.
        #[cfg(feature = "dom")]
        vm.enter(|cx| crate::dom::forward_console(cx));
        if vm.enter(|cx| cx.wants_collection()) {
            vm.collect();
        }
        r
    }

    fn start(&self, m: &'static ModInfo) {
        self.with(|cx| {
            if cx.run_module(m).is_err() {
                cx.report();
            }
            cx.run_jobs();
        });
    }
}

impl Logic for Page {
    fn open(&self, page: &str) -> bool {
        let Some((_, scripts)) = self.site.pages.iter().find(|p| p.0 == page) else {
            return false;
        };
        scripts.iter().for_each(|m| self.start(m));
        self.with(|cx| cx.loaded());
        true
    }

    fn run(&self, url: &str) -> bool {
        let m = self.site.modules.iter().find(|m| m.url == url);
        m.is_some_and(|m| {
            self.start(m);
            true
        })
    }

    fn event(&self, kind: &str, target: Node, cancelable: bool, data: &[f64], text: &str) -> u32 {
        self.with(|cx| cx.user_event(kind, target, cancelable, data, text))
    }

    fn user_event(&self, name: &str, numbers: &[f64], strings: &[u8]) -> bool {
        let strings = krate_logic_abi::unpack(strings).1;
        let strings: Vec<_> = strings.iter().map(|s| String::from_utf8_lossy(s)).collect();
        // An edit a script asked for says its events while that script runs.
        let again = self.running.again(|cx| cx.told(name, numbers, &strings));
        again.unwrap_or_else(|| {
            self.with(|cx| {
                let prevented = cx.told(name, numbers, &strings);
                cx.run_jobs();
                prevented
            })
        })
    }

    /// Everything that is due, but no more than a hundred tasks: a page that
    /// starts new ones forever must not stop the window.
    fn pump(&self) -> f64 {
        for _ in 0..100 {
            match self.with(|cx| cx.turn(false)) {
                Some(ms) if ms <= 0.0 => {}
                Some(ms) => return ms,
                None => return -1.0,
            }
        }
        0.0
    }

    fn frame(&self) -> bool {
        self.with(|cx| cx.wants_frame() && cx.run_frame())
    }

    fn environment_changed(&self, resized: bool) {
        self.with(|cx| cx.environment_changed(resized));
    }

    fn scrolled(&self) {
        self.with(|cx| cx.scrolled());
    }

    fn answer(&self, id: u32, part: u32, status: u32, text: &str, bytes: &[u8]) {
        self.with(|cx| cx.answer(id, part, status, text, bytes));
    }

    fn tell(&self, object: &str, method: &str, arguments: &str) -> bool {
        self.with(|cx| {
            let r = cx.tell(object, method, arguments);
            let told = r.unwrap_or_else(|_| {
                cx.report();
                true
            });
            cx.run_jobs();
            told
        })
    }

    fn unload(&self) {
        self.with(|cx| {
            let window = crate::V::Obj(cx.global());
            let _ = crate::dom::fire(cx, window, crate::dom::H::Event, "pagehide", false);
        });
        // The table that serves this page is never freed: its values are.
        *self.vm.borrow_mut() = Vm::new();
    }

    fn traversed(&self, url: &str, state: &str) {
        self.with(|cx| cx.traversed(url, state));
    }

    fn open_first(&self, page: &str, count: u32) -> bool {
        let Some((_, scripts)) = self.site.pages.iter().find(|p| p.0 == page) else {
            return false;
        };
        let first = scripts.iter().take(count as usize);
        first.for_each(|m| self.start(m));
        true
    }

    fn discard(&self) {
        *self.vm.borrow_mut() = Vm::new();
    }

    fn collect(&self) {
        self.vm.borrow_mut().collect();
    }

    fn heap(&self) -> Vec<f64> {
        self.with(|cx| {
            let (wrappers, detached, _) = cx.node_count();
            [cx.pools.objs.len(), cx.pools.strs.len(), wrappers, detached]
                .map(|n| n as f64)
                .to_vec()
        })
    }
}

/// Exports the logic of an app from its library, for `krate_logic_abi::ENTRY`.
#[macro_export]
macro_rules! logic_library {
    ($site:expr) => {
        #[global_allocator]
        static MEMORY: $crate::alloc::Small = $crate::alloc::Small;

        /// # Safety
        /// `host` is a table of the renderer, which lives as long as the page.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn krate_logic_entry(
            version: u32,
            host: *const $crate::abi::Table,
        ) -> *const $crate::abi::Table {
            if version != $crate::abi::VERSION {
                return std::ptr::null();
            }
            // The runtime asks for the document while it is made.
            let page = std::panic::catch_unwind(|| {
                // SAFETY: as the caller says, and the versions are the same.
                let host = unsafe { $crate::abi::RemoteHost::new(host) };
                $crate::page::Page::new(Box::new(host), &$site)
            });
            page.map_or(std::ptr::null(), |page| {
                $crate::abi::serve_logic(Box::new(page))
            })
        }
    };
}
