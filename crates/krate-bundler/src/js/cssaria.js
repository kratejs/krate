// Keyboard and ARIA support of CSS scopes. A page gets the parts between
// "#if" and "#end" whose features its scopes have (scope_script.rs); the
// script of a page the router goes to replaces one that lacks some.
(function(){
var F="modal menu tabs accordion layer bridge",A=window.__krateAria;
if(A&&F.split(" ").every(function(f){return !f||A.f.split(" ").includes(f)}))return;
if(A)A.off();
if(window.__krateTabs)window.__krateTabs();
var C=new AbortController(),O=[];
function listen(t,f,c){D.addEventListener(t,f,{capture:!!c,signal:C.signal})}
window.__krateAria={f:F,off(){
C.abort();
O.forEach(function(o){o.disconnect()});
//#if modal
if(mdl){inertAround(mdl,false);D.documentElement.style.overflow=mdp}
//#end
window.__krateAria=null;
}};
var D=document,last=null,seq=0,queued=0;
var X="input[data-ka=x]";
function get(e,n){return e.getAttribute(n)}
function set(e,n,v){e.setAttribute(n,v)}
function $(s,r){return Array.from((r||D).querySelectorAll(s))}
function vis(e){return e.getClientRects().length>0&&getComputedStyle(e).visibility!=="hidden"}
function scope(n){
var a=n&&n.closest&&n.closest("[data-kz],[data-kportal]");
return a&&a._krateScope||a;
}
function panels(a){
return $("[data-ka=p]").filter(function(p){return scope(p)===a});
}
//#if modal
function topModal(){var ms=$("[aria-modal=true]").filter(shown);return ms[ms.length-1]}
//#end
function fire(el,name,event){
return !el||el.dispatchEvent(new CustomEvent("krate"+name,{detail:event,cancelable:true}));
}
function shown(m){
var a=scope(m),x=a&&own(a,X);
return vis(m)&&!(x&&x.checked)&&m.dataset.state!=="closed";
}
//#if modal menu
function foc(r){return $('a[href],button:not([disabled]),input:not([disabled]):not([aria-hidden=true]):not([type=hidden]),select,textarea,summary,[tabindex]:not([tabindex="-1"])',r).filter(vis)}
//#end
function lab(e){return e&&e.closest?e.closest(":is(label,[data-kfor])[data-ka]"):null}
function aim(l){return get(l,"data-kfor")||get(l,"for")}
function ctl(l){return D.getElementById(aim(l))}
function disabled(l){return l.matches(":disabled,[disabled],[aria-disabled=true]")}
function enabled(l){return !disabled(l)&&vis(l)}
function own(a,s){return $(s,a).find(function(n){return n.closest("[data-kz]")===a})}
function sync(root){
$(":is(label,[data-kfor])[data-ka]",root).forEach(function(l){
var m=get(l,"data-ka"),r=get(l,"role"),i=ctl(l),on=!!(i&&i.checked);
if(m==="a"){set(l,"aria-expanded","true")}
else if(m==="t"){
if(r==="tab"||r==="option")l.setAttribute("aria-selected",on);
if(l.hasAttribute("aria-expanded"))l.setAttribute("aria-expanded",on);
}
if(m==="t"||m==="a"){
var a=scope(l);
//#if tabs
var tl=l.closest("[role=tablist]");
if(tl&&tl.parentElement.hasAttribute("data-orientation"))tl.setAttribute("aria-orientation",tl.parentElement.dataset.orientation);
//#end
//#if accordion
if(a&&a.dataset.kz==="accordion"){
var item=l.closest("[data-accordion-item]");
if(item&&m==="t")item.dataset.state=on?"open":"closed";
}
//#end
var state=r==="tab"?(on?"active":"inactive"):(on||m==="a"?"open":"closed");
set(l,"data-state",state);
var p=D.getElementById(get(l,"aria-controls"));
if(p&&m==="t"){
set(p,"data-state",state);
//#if accordion
var kz=a&&a.dataset.kz;
if(kz==="accordion"||kz==="disclosure"){
var pr="--krate-"+(kz==="accordion"?kz:"collapsible")+"-content-";
p.style.setProperty(pr+"height",p.scrollHeight+"px");
p.style.setProperty(pr+"width",p.scrollWidth+"px");
}
//#end
//#if modal
if(a&&a.querySelector("[data-modal=false]")&&get(p,"role")==="dialog")p.removeAttribute("aria-modal");
//#end
//#if tabs
if(r==="tab"&&!p.hasAttribute("aria-labelledby")){if(!l.id)l.id="krk"+(++seq);set(p,"aria-labelledby",l.id)}
//#end
}
}
if(disabled(l)){set(l,"data-disabled","");set(l,"tabindex","-1");return}
set(l,"tabindex",(r==="tab"||r==="option")?(on?"0":"-1"):(r==="menuitem"?"-1":"0"));
});
}
//#if modal
function link(){
$("[role=dialog],[role=alertdialog]").forEach(function(d){
[["title","aria-labelledby"],["desc","aria-describedby"]].forEach(function(p){
var t=d.querySelector("[data-ka="+p[0]+"]");
if(!t||d.hasAttribute(p[1]))return;
if(!t.id)t.id="krk"+(++seq);
set(d,p[1],t.id);
});
});
}
//#end
//#if modal menu
function enter(p){
var f=get(p,"role")==="menu"?$("[role^=menuitem]",p).filter(enabled):foc(p);
var t=p.querySelector("[data-cancel]:not([disabled])")||f[0]||p;
t.focus();
return t;
}
//#end
function activate(l){last=l;l.click()}
//#if modal menu tabs accordion
function move(list,from,k){
var n=list.length,i=list.indexOf(from);
if(!n)return null;
if(k==="Home")i=0;else if(k==="End")i=n-1;else i=(i+(k==="next"?1:-1)+n)%n;
return list[i];
}
//#end
//#if modal
var mdl=null,mdp="",pd=null;
//#end
//#if modal
function inertAround(m,on){
for(var n=m;n&&n!==D.body&&n.parentNode;n=n.parentNode){
var ps=n.parentNode.children;
for(var i=0;i<ps.length;i++){
var s=ps[i];
if(s===n||/^(SCRIPT|STYLE|LINK|TEMPLATE)$/.test(s.tagName)||hid(s))continue;
if(on){if(!s.hasAttribute("inert")){set(s,"inert","");set(s,"data-kinert","")}}
else if(s.hasAttribute("data-kinert")){s.removeAttribute("inert");s.removeAttribute("data-kinert")}
}
}
}
function modal(){
var m=topModal()||null;
if(m===mdl)return;
if(mdl){inertAround(mdl,false);D.documentElement.style.overflow=mdp}
mdl=m;
if(m){mdp=D.documentElement.style.overflow;D.documentElement.style.overflow="hidden";inertAround(m,true)}
}
listen("pointerdown",function(e){pd=e.target},true);
listen("click",function(e){
var m=mdl,t=e.target,down=pd;
pd=null;
if(!m||get(m,"role")==="alertdialog"||!t||t.tagName==="INPUT"||m.contains(t)||(down&&m.contains(down)))return;
var a=scope(m),x=a&&own(a,X);
if(x&&!x.checked){e.preventDefault();e.stopPropagation();if(fire(m,"outside",e))x.click()}
},true);
//#end
listen("click",function(e){
if(e.defaultPrevented)return;
var l=lab(e.target);
if(l&&(disabled(l)||l.closest("[data-scope-disabled]")||l.closest("[data-collapsible=false]")&&get(l,"aria-expanded")==="true")){e.preventDefault();return}
//#if bridge
if(l&&l.hasAttribute("data-kfor")){
const i=ctl(l),a=scope(l);
if(!i||!a)return;
e.preventDefault();
var x=own(a,X);
if(i.checked&&x&&i!==x)x.click();else i.click();
return;
}
if(hid(e.target)){
const i=e.target,a=scope(i);
if(!a||a._driving||!i.classList.contains("krc-h"))return;
var b=own(a,"[data-kzo]"),v=i.value;
if(b&&(b.hasAttribute("data-kopen")||b.hasAttribute("data-kvalue"))){
e.preventDefault();
b._requested=v;
setTimeout(function(){if(b._requested===v)delete b._requested},0);
b.dispatchEvent(new CustomEvent("toggle",{detail:{open:get(i,"data-ka")!=="x",value:v}}));
}
}
//#end
});
//#if layer
listen("pointerdown",function(e){
$("[data-kz=menu],[data-kz=menubar],[data-kz=popover],[data-kz=nav]").forEach(function(a){
var x=own(a,X);
if(!x||x.checked||a.contains(e.target)||scope(e.target)===a)return;
var panel=panels(a).find(shown);
if(fire(panel,"outside",e))x.click();
});
});
//#end
//#if menu
function owner(a){return $("[data-ka=a]",a).find(vis)}
//#end
listen("click",function(e){var l=lab(e.target);if(l)last=l},true);
function hid(e){return!!e&&e.tagName==="INPUT"&&get(e,"aria-hidden")==="true"}
listen("change",function(e){
var i=e.target,a=i.closest?scope(i):null;
if(!a||!hid(i))return;
var act=D.activeElement,from=lab(act)||last,tgt=null;
var lost=!act||act===D.body||hid(act)||!vis(act);
last=null;
//#if modal
var old=mdl;
//#end
sync(a);
a.dispatchEvent(new CustomEvent("kratesync"));
//#if modal
modal();
//#end
if(get(i,"data-ka")==="x"){
if(!i.checked)return;
var t=$("[data-ka=t]",a).find(function(l){return aim(l)===a._o});
var left=a._panel;
//#if modal
left=old||left;
//#end
if(t&&vis(t)&&(lost||!vis(act))&&fire(left,"closefocus",e))tgt=t;
}else if(i.checked&&own(a,X)){
a._o=i.id;
var pid=from&&get(from,"aria-controls"),p=pid&&D.getElementById(pid);
if(!p||scope(p)!==a)p=panels(a).find(shown);
a._panel=p;
//#if modal menu
if(p&&/^(dialog|alertdialog|menu)$/.test(get(p,"role")||"")){if(fire(p,"openfocus",e))tgt=enter(p)}
else
//#end
if(from&&lost){
var alt=from.nextElementSibling;
if(alt&&get(alt,"data-ka")==="a"&&vis(alt))tgt=alt;
}
}else if(from&&vis(from)){tgt=from}
if(tgt&&tgt.ownerDocument.activeElement!==tgt)tgt.focus();
var sx=own(a,X);
if(i.checked){
var d={open:!sx||!sx.checked,value:sx&&sx.checked?"":i.value};
if(sx)a.dispatchEvent(new CustomEvent("krateopenchange",{detail:d}));
//#if bridge
$("[data-kzo]",a).filter(function(b){return b.closest("[data-kz]")===a}).forEach(function(b){if(!a._driving||b._requested!==d.value)b.dispatchEvent(new CustomEvent("toggle",{detail:d}));delete b._requested});
//#end
}
setTimeout(function(){
if(!hid(D.activeElement))return;
var f=tgt&&vis(tgt)?tgt:(from&&vis(from)?from:null);
if(f)f.focus();
},0);
},true);
listen("keydown",function(e){
if(e.defaultPrevented||e.isComposing)return;
var t=e.target,k=e.key,l=lab(t),p=t.closest?t.closest("[data-ka=p]"):null,a=t.closest?scope(t):null;
//#if modal
if(!a&&k==="Escape"){
var om=topModal();
if(om){t=om;p=om;a=scope(om)}
}
//#end
if(!a)return;
if(k==="Escape"&&t.closest("[data-krate-sub]"))return;
if(k==="Escape"){
var x=own(a,X);
if(p&&(!x||x.checked)&&scope(p)!==a){a=scope(p);x=a&&own(a,X)}
if(x&&!x.checked&&(p||hid(t)||(l&&get(l,"aria-expanded")==="true"))){e.preventDefault();if(fire(p||a._panel,"escape",e))x.click()}
return;
}
//#if modal
if(k==="Tab"){
var m=t.closest("[aria-modal=true]")||mdl;
if(!m)return;
var f=foc(m);
if(!f.length){e.preventDefault();m.focus();return}
if(e.shiftKey&&(t===f[0]||t===m)){e.preventDefault();f[f.length-1].focus()}
else if(!e.shiftKey&&t===f[f.length-1]){e.preventDefault();f[0].focus()}
return;
}
//#end
//#if menu
if(!l&&t.matches("[data-ka=c][role^=menuitem]")&&!disabled(t)){
var menu=t.closest("[role=menu]"),key=k==="ArrowDown"?"next":k==="ArrowUp"?"prev":k;
if(menu&&/^(next|prev|Home|End)$/.test(key)){
var item=move($("[role^=menuitem]",menu).filter(function(el){return enabled(el)&&el.closest("[role=menu]")===menu}),t,key);
if(item){e.preventDefault();item.focus()}
}
return;
}
//#end
if(!l||l!==t||disabled(l))return;
var r=get(l,"role"),mk=get(l,"data-ka");
if(k==="Enter"||k===" "){e.preventDefault();activate(l);return}
var rtl=getComputedStyle(l).direction==="rtl",dir=k==="ArrowRight"?(rtl?"prev":"next"):k==="ArrowLeft"?(rtl?"next":"prev"):k==="ArrowDown"?"next":k==="ArrowUp"?"prev":(k==="Home"||k==="End")?k:"";
if(!dir){
//#if menu
if(r==="menuitem"&&k.length===1&&!e.ctrlKey&&!e.metaKey&&!e.altKey){
var ms=$("[data-ka=c]",l.closest("[role=menu]")||a).filter(enabled),mi=ms.indexOf(l),ch=k.toLowerCase();
var hit=ms.slice(mi+1).concat(ms.slice(0,mi+1)).find(function(x){return !(get(x,"data-text-value")||x.textContent||"").trim().toLowerCase().indexOf(ch)});
if(hit){e.preventDefault();hit.focus()}
}
//#end
return;
}
var n;
//#if accordion
if(a.dataset.kz==="accordion"){
var horizontal=l.closest("[data-orientation=horizontal]");
if(/^Arrow/.test(k)&&!!horizontal!==(k==="ArrowLeft"||k==="ArrowRight"))return;
n=move($("[data-ka=t],[data-ka=a]",a).filter(function(el){return scope(el)===a&&enabled(el)}),l,dir);
if(n){e.preventDefault();n.focus()}
return;
}
//#end
//#if tabs
if(r==="tab"||r==="option"){
var tl=l.closest("[role=tablist],[role=listbox]");
if(r==="tab"&&/^Arrow/.test(k)&&((k==="ArrowDown"||k==="ArrowUp")!==!!(tl&&get(tl,"aria-orientation")==="vertical")))return;
n=move($("[data-ka=t]",tl||a).filter(enabled),l,dir);
if(n){
e.preventDefault();
if(tl&&get(tl,"data-loop")==="false"&&((dir==="next"&&n.compareDocumentPosition(l)&4)||(dir==="prev"&&n.compareDocumentPosition(l)&2)))return;
if(l.closest("[data-activation=manual]")){l.tabIndex=-1;n.tabIndex=0;n.focus()}
else{n.focus();n.click()}
}
}
//#end
//#if menu
if(r==="menuitem"&&mk==="c"){
var pm=l.closest("[role=menu]");
if(k==="ArrowLeft"||k==="ArrowRight"){
var o=owner(a),hs=$("[aria-haspopup=menu][data-ka=a],[aria-haspopup=menu][data-ka=t]",a).filter(enabled);
if(o&&get(a,"data-kz")==="menubar"){var nx=move(hs,o,dir);if(nx){e.preventDefault();activate(nx)}}
return;
}
n=move($("[data-ka=c]",pm||a).filter(enabled),l,dir);
if(n){e.preventDefault();n.focus()}
}else if(r==="button"&&get(l,"aria-haspopup")==="menu"){
if(get(a,"data-kz")==="menubar"&&(k==="ArrowLeft"||k==="ArrowRight")){
var hb=$("[aria-haspopup=menu][data-ka=a],[aria-haspopup=menu][data-ka=t]",a).filter(enabled);
n=move(hb,l,dir);
if(n){e.preventDefault();if(mk==="a")activate(n);else n.focus()}
}else if(k==="ArrowDown"&&mk==="t"){e.preventDefault();activate(l)}
}
//#end
},false);
//#if modal
listen("focusin",function(e){
var m=topModal();
if(m&&!m.contains(e.target)&&!hid(e.target))enter(m);
},true);
//#end
//#if bridge
function drive(el){
var a=scope(el);
if(!a)return;
var w=get(el,"data-kopen"),v=get(el,"data-kvalue"),x=own(a,X);
var r=w==="closed"?x:own(a,"input[type=radio]:not([data-ka=x])");
if(v!==null)r=$("input[type=radio]",a).find(function(n){return n.closest("[data-kz]")===a&&n.value===v});
if(r&&!r.checked&&(v!==null||w==="closed"||w==="open"&&x&&x.checked)){
a._driving=true;
try{r.click()}finally{a._driving=false}
}
}
//#end
function first(){
sync(D);
//#if modal
link();
modal();
//#end
//#if bridge
$("[data-kopen],[data-kvalue]").forEach(drive);
//#end
//#if modal
var m=topModal();
if(m&&!m.contains(D.activeElement))enter(m);
//#end
}
if(window.MutationObserver){
//#if bridge
O[1]=new MutationObserver(function(ms){ms.forEach(function(m){drive(m.target)})});
O[1].observe(D.documentElement,{attributes:true,attributeFilter:["data-kopen","data-kvalue"],subtree:true});
//#end
O[0]=new MutationObserver(function(){
if(queued)return;
queued=1;
requestAnimationFrame(function(){queued=0;if(!C.signal.aborted)first()});
});
O[0].observe(D.documentElement,{childList:true,subtree:true});
}
if(D.readyState!=="loading")first();else listen("DOMContentLoaded",first);
})();
