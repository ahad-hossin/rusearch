//! What you changed on a site: things hidden, your own styles and script, zoom, darkness.

use crate::address;
use crate::store;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

const FILE: &str = "sites.json";
#[cfg(not(test))]
fn file() -> &'static str { FILE }
#[cfg(test)]
fn file() -> String { store::test_name(FILE) }

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Site {
    /// Selectors.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hide: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub css: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub js: String,
    /// percent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark: Option<bool>,
}

impl Site {
    fn tidy(&mut self) {
        let mut seen = vec![];
        self.hide.retain_mut(|h| { *h = h.trim().to_string(); !h.is_empty() && !seen.contains(h) && { seen.push(h.clone()); true } });
        if self.css.trim().is_empty() { self.css.clear(); }
        if self.js.trim().is_empty() { self.js.clear(); }
    }
    fn is_empty(&self) -> bool { *self == Site::default() }
}

#[derive(Default)]
pub struct Sites { pub map: BTreeMap<String, Site> }

/// `https://www.Example.com/x`, `www.example.com` and `example.com` alike.
fn name(site: &str) -> String {
    let s = site.trim();
    address::site(s).or_else(|| address::site(&format!("https://{s}"))).unwrap_or_default()
}

impl Sites {
    pub fn load() -> Sites {
        let Some(data) = store::read(&file()) else { return Sites::default() };
        let Ok(all) = serde_json::from_slice::<BTreeMap<String, serde_json::Value>>(&data) else {
            store::write(&format!("{}.damaged", file()), data);
            return Sites::default();
        };
        // One site written wrongly by hand doesn't cost the others.
        Sites { map: all.into_iter().filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?))).collect() }
    }

    pub fn save(&self) {
        if let Ok(b) = serde_json::to_vec_pretty(&self.map) { store::write(&file(), b); }
    }

    pub fn for_url(&self, url: &str) -> Option<&Site> {
        if self.map.is_empty() { return None; }
        self.map.get(&address::site(url)?)
    }

    /// Changes a site, given by name or by any address on it. One left with nothing goes. Saves.
    pub fn edit(&mut self, site: &str, f: impl FnOnce(&mut Site)) {
        let name = name(site);
        if name.is_empty() { return; }
        let mut s = self.map.remove(&name).unwrap_or_default();
        f(&mut s);
        s.tidy();
        if !s.is_empty() { self.map.insert(name, s); }
        self.save();
    }

    /// Everything as one source for the start of every document. A syntax
    /// error in one site's own script stops all of it, so prefer `scripts`.
    pub fn script(&self) -> Option<String> {
        let all = self.scripts();
        (!all.is_empty()).then(|| all.join("\n"))
    }

    /// The same as separate sources, to be added one by one: first what is
    /// hidden and styled everywhere, then each site's own script by itself.
    pub fn scripts(&self) -> Vec<String> {
        let looks: serde_json::Map<String, serde_json::Value> = self.map.iter().filter(|(_, s)| !s.hide.is_empty() || !s.css.is_empty())
            .map(|(k, s)| (k.clone(), json!([s.hide, s.css]))).collect();
        let mut out = vec![];
        if !looks.is_empty() { out.push(LOOKS.replace("SITES", &serde_json::Value::Object(looks).to_string())); }
        for (k, s) in self.map.iter().filter(|(_, s)| !s.js.is_empty()) {
            // Written into the source rather than evaluated, which a strict
            // page forbids. It runs once the page is there to work on.
            out.push(format!("if({HERE}==={}){{let run=function(){{\n{}\n}};document.readyState==='loading'?addEventListener('DOMContentLoaded',()=>run.call(window),{{once:true}}):run.call(window)}}", json!(k), s.js));
        }
        out
    }
}

const HERE: &str = r"location.hostname.replace(/^www\.(?=.)/,'').replace(/\.$/,'')";

/// Constructed sheets need no element to hang from and no leave from the
/// page's CSP. The layer, first of all, makes our `!important` win over the page's own. A
/// page that sets its list of sheets anew would drop ours, so ours go back in.
const LOOKS: &str = r"(()=>{'use strict';
const s={__proto__:null,...SITES}[location.hostname.replace(/^www\.(?=.)/,'').replace(/\.$/,'')];
if(!s)return;
let hide=[],css=[];
if(s[0].length){const h=new CSSStyleSheet();for(const q of s[0])try{document.createDocumentFragment().querySelector(q);h.insertRule('@layer rusearch{'+q+'{display:none!important}}',h.cssRules.length)}catch{}hide=[h]}
if(s[1])try{const c=new CSSStyleSheet();c.replaceSync(s[1]);css=[c]}catch{}
const d=Object.getOwnPropertyDescriptor(Document.prototype,'adoptedStyleSheets')||Object.getOwnPropertyDescriptor(DocumentOrShadowRoot.prototype,'adoptedStyleSheets');
const get=d.get.bind(document),set=d.set.bind(document);
const put=v=>set([...hide,...[...v].filter(x=>x!==hide[0]&&x!==css[0]),...css]);
put(get());
Object.defineProperty(document,'adoptedStyleSheets',{configurable:true,enumerable:true,get,set:put});
})();";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_and_reading_back() {
        store::test_init();
        let mut s = Sites::default();
        assert_eq!(s.script(), None);
        s.edit("https://www.A.com/x", |s| s.hide = vec![" .ad ".into(), "".into(), ".ad".into()]);
        s.edit("b.com", |s| s.zoom = Some(125));
        s.edit("", |s| s.zoom = Some(1));
        assert_eq!(s.for_url("http://a.com/y").unwrap().hide, [".ad"]);
        assert!(s.for_url("https://sub.a.com/").is_none() && s.for_url("about:blank").is_none());
        store::flush();
        assert_eq!(std::fs::read_to_string(store::dir().join(file())).unwrap().split_whitespace().collect::<String>(), r#"{"a.com":{"hide":[".ad"]},"b.com":{"zoom":125}}"#);
        assert_eq!(Sites::load().map, s.map);
        s.edit("a.com", |s| { s.hide.clear(); s.css = "  ".into() });
        assert_eq!(s.map.len(), 1);
        assert_eq!(s.script(), None);
        store::write(&file(), br#"{"a.com":{"zoom":"big"},"b.com":{"dark":true,"later":1}}"#.to_vec());
        let s = Sites::load();
        assert_eq!((s.map.len(), s.map["b.com"].dark), (1, Some(true)));
        store::write(&file(), b"[".to_vec());
        assert!(Sites::load().map.is_empty());
        assert!(store::read(&(file() + ".damaged")).is_some());
    }

    /// Writes what the browser test loads.
    #[test]
    fn scripts_for_the_browser_test() {
        store::test_init();
        let mut s = Sites::default();
        s.edit("a.test", |s| {
            s.hide = vec!["#ad".into(), "}}}bad[[".into(), "x{}body".into(), ".b > i".into(), "#late::before".into(), ".one, .two".into()];
            s.css = "@import 'x'; h1{color:rgb(1, 2, 3)} /* </script>\u{2028}'`${x}\\ */ p{color:rgb(4, 5, 6)}".into();
            s.js = "document.title += ' js:' + document.querySelectorAll('h1').length + (this === window); // end".into();
        });
        s.edit("typo.test", |s| s.js = "let a = ;".into());
        s.edit("__proto__", |s| s.css = "h1{color:red}".into());
        assert_eq!(s.scripts().len(), 3);
        let mut fine = Sites { map: s.map.clone() };
        fine.map.remove("typo.test");
        if let Ok(to) = std::env::var("SITES_OUT") { std::fs::write(to, json!({"parts": s.scripts(), "whole": fine.script()}).to_string()).unwrap(); }
    }
}
