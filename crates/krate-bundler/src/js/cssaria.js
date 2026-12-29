(function(){
if(window.__krateTabs)window.__krateTabs();
if(window.__krateAria)return;
window.__krateAria=1;
var D=document,last=null,seq=0,queued=0;
function $(s,r){return Array.prototype.slice.call((r||D).querySelectorAll(s))}
function vis(e){return e.getClientRects().length>0&&getComputedStyle(e).visibility!=="hidden"}
function scope(n){
var a=n&&n.closest&&n.closest("[data-kz],[data-kportal]");
return a&&a._krateScope||a;
}
function panels(a){
return $("[data-ka=p]").filter(function(p){return scope(p)===a});
}
function topModal(){var ms=$("[aria-modal=true]").filter(shown);return ms[ms.length-1]}
function fire(el,name,event){
return !el||el.dispatchEvent(new CustomEvent("krate"+name,{detail:event,cancelable:true}));
}
function shown(m){
var a=scope(m),x=a&&own(a,"input[data-ka=x]");
return vis(m)&&!(x&&x.checked)&&m.dataset.state!=="closed";
}
function foc(r){return $('a[href],button:not([disabled]),input:not([disabled]):not([aria-hidden=true]):not([type=hidden]),select,textarea,summary,[tabindex]:not([tabindex="-1"])',r).filter(vis)}
function lab(e){return e&&e.closest?e.closest(":is(label,[data-kfor])[data-ka]"):null}
function ctl(l){return D.getElementById((l.getAttribute("data-kfor")||l.getAttribute("for")))}
function disabled(l){return l.matches(":disabled,[disabled],[aria-disabled=true]")}
function enabled(l){return !disabled(l)&&vis(l)}
function own(a,s){return $(s,a).find(function(n){return n.closest("[data-kz]")===a})}
function sync(root){
$(":is(label,[data-kfor])[data-ka]",root).forEach(function(l){
var m=l.getAttribute("data-ka"),r=l.getAttribute("role"),i=ctl(l),on=!!(i&&i.checked);
if(m==="a"){l.setAttribute("aria-expanded","true")}
else if(m==="t"){
if(r==="tab"||r==="option")l.setAttribute("aria-selected",on?"true":"false");
if(l.hasAttribute("aria-expanded"))l.setAttribute("aria-expanded",on?"true":"false");
}
if(m==="t"||m==="a"){
var a=scope(l),tl=l.closest("[role=tablist]");
if(tl&&tl.parentElement.hasAttribute("data-orientation"))tl.setAttribute("aria-orientation",tl.parentElement.dataset.orientation);
if(a&&a.dataset.kz==="accordion"){
var item=l.closest("[data-accordion-item]");
if(item&&m==="t")item.dataset.state=on?"open":"closed";
}
var state=r==="tab"?(on?"active":"inactive"):(on||m==="a"?"open":"closed");
l.setAttribute("data-state",state);
var p=D.getElementById(l.getAttribute("aria-controls"));
if(p&&m==="t"){
p.setAttribute("data-state",state);
var kz=a&&a.dataset.kz;
if(kz==="accordion"||kz==="disclosure"){
var pr="--krate-"+(kz==="accordion"?kz:"collapsible")+"-content-";
p.style.setProperty(pr+"height",p.scrollHeight+"px");
p.style.setProperty(pr+"width",p.scrollWidth+"px");
}
if(a&&a.querySelector("[data-modal=false]")&&p.getAttribute("role")==="dialog")p.removeAttribute("aria-modal");
if(r==="tab"&&!p.hasAttribute("aria-labelledby")){if(!l.id)l.id="krk"+(++seq);p.setAttribute("aria-labelledby",l.id)}
}
}
if(disabled(l)){l.setAttribute("data-disabled","");l.setAttribute("tabindex","-1");return}
l.setAttribute("tabindex",(r==="tab"||r==="option")?(on?"0":"-1"):(r==="menuitem"?"-1":"0"));
});
}
function link(){
$("[role=dialog],[role=alertdialog]").forEach(function(d){
[["title","aria-labelledby"],["desc","aria-describedby"]].forEach(function(p){
var t=d.querySelector("[data-ka="+p[0]+"]");
if(!t||d.hasAttribute(p[1]))return;
if(!t.id)t.id="krk"+(++seq);
d.setAttribute(p[1],t.id);
});
});
}
function enter(p){
var f=p.getAttribute("role")==="menu"?$("[role^=menuitem]",p).filter(enabled):foc(p);
var t=p.querySelector("[data-cancel]:not([disabled])")||f[0]||p;
t.focus();
return t;
}
function activate(l){last=l;l.click()}
function move(list,from,k){
var n=list.length,i=list.indexOf(from);
if(!n)return null;
if(k==="Home")i=0;else if(k==="End")i=n-1;else i=(i+(k==="next"?1:-1)+n)%n;
return list[i];
}
var mdl=null,mdp="",pd=null;
function inertAround(m,on){
for(var n=m;n&&n!==D.body&&n.parentNode;n=n.parentNode){
var ps=n.parentNode.children;
for(var i=0;i<ps.length;i++){
var s=ps[i];
if(s===n||/^(SCRIPT|STYLE|LINK|TEMPLATE)$/.test(s.tagName)||hid(s))continue;
if(on){if(!s.hasAttribute("inert")){s.setAttribute("inert","");s.setAttribute("data-kinert","")}}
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
D.addEventListener("pointerdown",function(e){pd=e.target},true);
D.addEventListener("click",function(e){
var m=mdl,t=e.target,down=pd;
pd=null;
if(!m||m.getAttribute("role")==="alertdialog"||!t||t.tagName==="INPUT"||m.contains(t)||(down&&m.contains(down)))return;
var a=scope(m),x=a&&own(a,"input[data-ka=x]");
if(x&&!x.checked){e.preventDefault();e.stopPropagation();if(fire(m,"outside",e))x.click()}
},true);
D.addEventListener("click",function(e){
if(e.defaultPrevented)return;
var l=lab(e.target);
if(l&&(disabled(l)||l.closest("[data-scope-disabled]")||l.closest("[data-collapsible=false]")&&l.getAttribute("aria-expanded")==="true")){e.preventDefault();return}
if(l&&l.hasAttribute("data-kfor")){
const i=ctl(l),a=scope(l);
if(!i||!a)return;
e.preventDefault();
var x=own(a,"input[data-ka=x]");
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
b.dispatchEvent(new CustomEvent("toggle",{detail:{open:i.getAttribute("data-ka")!=="x",value:v}}));
}
}
});
D.addEventListener("pointerdown",function(e){
$("[data-kz=menu],[data-kz=menubar],[data-kz=popover],[data-kz=nav]").forEach(function(a){
var x=own(a,"input[data-ka=x]");
if(!x||x.checked||a.contains(e.target)||scope(e.target)===a)return;
var panel=panels(a).find(shown);
if(fire(panel,"outside",e))x.click();
});
});
function owner(a){return $("[data-ka=a]",a).find(vis)}
D.addEventListener("click",function(e){var l=lab(e.target);if(l)last=l},true);
function hid(e){return!!e&&e.tagName==="INPUT"&&e.getAttribute("aria-hidden")==="true"}
D.addEventListener("change",function(e){
var i=e.target,a=i.closest?scope(i):null;
if(!a||!hid(i))return;
var act=D.activeElement,from=lab(act)||last,tgt=null;
var lost=!act||act===D.body||hid(act)||!vis(act);
last=null;
var old=mdl;
sync(a);
a.dispatchEvent(new CustomEvent("kratesync"));
modal();
if(i.getAttribute("data-ka")==="x"){
if(!i.checked)return;
var t=$("[data-ka=t]",a).find(function(l){return (l.getAttribute("data-kfor")||l.getAttribute("for"))===a._o});
if(t&&vis(t)&&(lost||!vis(act))&&fire(old||a._panel,"closefocus",e))tgt=t;
}else if(i.checked&&own(a,"input[data-ka=x]")){
a._o=i.id;
var pid=from&&from.getAttribute("aria-controls"),p=pid&&D.getElementById(pid);
if(!p||scope(p)!==a)p=panels(a).find(shown);
a._panel=p;
if(p&&/^(dialog|alertdialog|menu)$/.test(p.getAttribute("role")||"")){if(fire(p,"openfocus",e))tgt=enter(p)}
else if(from&&lost){
var alt=from.nextElementSibling;
if(alt&&alt.getAttribute("data-ka")==="a"&&vis(alt))tgt=alt;
}
}else if(from&&vis(from)){tgt=from}
if(tgt&&tgt.ownerDocument.activeElement!==tgt)tgt.focus();
var sx=own(a,"input[data-ka=x]");
if(i.checked){
var d={open:!sx||!sx.checked,value:sx&&sx.checked?"":i.value};
if(sx)a.dispatchEvent(new CustomEvent("krateopenchange",{detail:d}));
$("[data-kzo]",a).filter(function(b){return b.closest("[data-kz]")===a}).forEach(function(b){if(!a._driving||b._requested!==d.value)b.dispatchEvent(new CustomEvent("toggle",{detail:d}));delete b._requested});
}
setTimeout(function(){
if(!hid(D.activeElement))return;
var f=tgt&&vis(tgt)?tgt:(from&&vis(from)?from:null);
if(f)f.focus();
},0);
},true);
D.addEventListener("keydown",function(e){
if(e.defaultPrevented||e.isComposing)return;
var t=e.target,k=e.key,l=lab(t),p=t.closest?t.closest("[data-ka=p]"):null,a=t.closest?scope(t):null;
if(!a&&k==="Escape"){
var om=topModal();
if(om){t=om;p=om;a=scope(om)}
}
if(!a)return;
if(k==="Escape"&&t.closest("[data-krate-sub]"))return;
if(k==="Escape"){
var x=own(a,"input[data-ka=x]");
if(p&&(!x||x.checked)&&scope(p)!==a){a=scope(p);x=a&&own(a,"input[data-ka=x]")}
if(x&&!x.checked&&(p||hid(t)||(l&&l.getAttribute("aria-expanded")==="true"))){e.preventDefault();if(fire(p||a._panel,"escape",e))x.click()}
return;
}
if(k==="Tab"){
var m=t.closest("[aria-modal=true]")||mdl;
if(!m)return;
var f=foc(m);
if(!f.length){e.preventDefault();m.focus();return}
if(e.shiftKey&&(t===f[0]||t===m)){e.preventDefault();f[f.length-1].focus()}
else if(!e.shiftKey&&t===f[f.length-1]){e.preventDefault();f[0].focus()}
return;
}
if(!l&&t.matches("[data-ka=c][role^=menuitem]")&&!disabled(t)){
var menu=t.closest("[role=menu]"),key=k==="ArrowDown"?"next":k==="ArrowUp"?"prev":k;
if(menu&&/^(next|prev|Home|End)$/.test(key)){
var item=move($("[role^=menuitem]",menu).filter(function(el){return enabled(el)&&el.closest("[role=menu]")===menu}),t,key);
if(item){e.preventDefault();item.focus()}
}
return;
}
if(!l||l!==t||disabled(l))return;
var r=l.getAttribute("role"),mk=l.getAttribute("data-ka");
if(k==="Enter"||k===" "){e.preventDefault();activate(l);return}
var rtl=getComputedStyle(l).direction==="rtl",dir=k==="ArrowRight"?(rtl?"prev":"next"):k==="ArrowLeft"?(rtl?"next":"prev"):k==="ArrowDown"?"next":k==="ArrowUp"?"prev":(k==="Home"||k==="End")?k:"";
if(!dir){
if(r==="menuitem"&&k.length===1&&!e.ctrlKey&&!e.metaKey&&!e.altKey){
var ms=$("[data-ka=c]",l.closest("[role=menu]")||a).filter(enabled),mi=ms.indexOf(l),ch=k.toLowerCase();
var hit=ms.slice(mi+1).concat(ms.slice(0,mi+1)).find(function(x){return !(x.getAttribute("data-text-value")||x.textContent||"").trim().toLowerCase().indexOf(ch)});
if(hit){e.preventDefault();hit.focus()}
}
return;
}
var n;
if(a.dataset.kz==="accordion"){
var horizontal=l.closest("[data-orientation=horizontal]");
if(/^Arrow/.test(k)&&!!horizontal!==(k==="ArrowLeft"||k==="ArrowRight"))return;
n=move($("[data-ka=t],[data-ka=a]",a).filter(function(el){return scope(el)===a&&enabled(el)}),l,dir);
if(n){e.preventDefault();n.focus()}
return;
}
if(r==="tab"||r==="option"){
var tl=l.closest("[role=tablist],[role=listbox]");
if(r==="tab"&&/^Arrow/.test(k)&&((k==="ArrowDown"||k==="ArrowUp")!==!!(tl&&tl.getAttribute("aria-orientation")==="vertical")))return;
n=move($("[data-ka=t]",tl||a).filter(enabled),l,dir);
if(n){
e.preventDefault();
if(tl&&tl.getAttribute("data-loop")==="false"&&((dir==="next"&&n.compareDocumentPosition(l)&4)||(dir==="prev"&&n.compareDocumentPosition(l)&2)))return;
if(l.closest("[data-activation=manual]")){l.tabIndex=-1;n.tabIndex=0;n.focus()}
else{n.focus();n.click()}
}
}else if(r==="menuitem"&&mk==="c"){
var pm=l.closest("[role=menu]");
if(k==="ArrowLeft"||k==="ArrowRight"){
var o=owner(a),hs=$("[aria-haspopup=menu][data-ka=a],[aria-haspopup=menu][data-ka=t]",a).filter(enabled);
if(o&&a.getAttribute("data-kz")==="menubar"){var nx=move(hs,o,dir);if(nx){e.preventDefault();activate(nx)}}
return;
}
n=move($("[data-ka=c]",pm||a).filter(enabled),l,dir);
if(n){e.preventDefault();n.focus()}
}else if(r==="button"&&l.getAttribute("aria-haspopup")==="menu"){
if(a.getAttribute("data-kz")==="menubar"&&(k==="ArrowLeft"||k==="ArrowRight")){
var hb=$("[aria-haspopup=menu][data-ka=a],[aria-haspopup=menu][data-ka=t]",a).filter(enabled);
n=move(hb,l,dir);
if(n){e.preventDefault();if(mk==="a")activate(n);else n.focus()}
}else if(k==="ArrowDown"&&mk==="t"){e.preventDefault();activate(l)}
}
},false);
D.addEventListener("focusin",function(e){
var m=topModal();
if(m&&!m.contains(e.target)&&!hid(e.target))enter(m);
},true);
function drive(el){
var a=scope(el);
if(!a)return;
var w=el.getAttribute("data-kopen"),v=el.getAttribute("data-kvalue"),x=own(a,"input[data-ka=x]");
var r=w==="closed"?x:own(a,"input[type=radio]:not([data-ka=x])");
if(v!==null)r=$("input[type=radio]",a).find(function(n){return n.closest("[data-kz]")===a&&n.value===v});
if(r&&!r.checked&&(v!==null||w==="closed"||w==="open"&&x&&x.checked)){
a._driving=true;
try{r.click()}finally{a._driving=false}
}
}
function init(){sync(D);link();modal()}
function first(){
init();
$("[data-kopen],[data-kvalue]").forEach(drive);
var m=topModal();
if(m&&!m.contains(D.activeElement))enter(m);
}
if(window.MutationObserver){
new MutationObserver(function(ms){ms.forEach(function(m){drive(m.target)})}).observe(D.documentElement,{attributes:true,attributeFilter:["data-kopen","data-kvalue"],subtree:true});
new MutationObserver(function(){
if(queued)return;
queued=1;
requestAnimationFrame(function(){queued=0;first()});
}).observe(D.documentElement,{childList:true,subtree:true});
}
if(D.readyState!=="loading")first();else D.addEventListener("DOMContentLoaded",first);
})();
