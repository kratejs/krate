(function(){
var a=window.__krateAria;
if(a){
if(a.f.includes('tabs'))return;
a.off()
}
if(window.__krateTabs)return;
var d=document;
function tabs(t){return Array.from(t.querySelectorAll('[role=tab]')).filter(function(l){return l.closest('[role=tablist]')===t})}
function sync(){
d.querySelectorAll('[role=tablist]').forEach(function(t){
if(!t.closest('[data-kz=tabs]'))return;
if(t.parentElement.dataset.orientation)t.setAttribute('aria-orientation',t.parentElement.dataset.orientation);
tabs(t).forEach(function(l){
var i=d.getElementById(l.htmlFor),p=d.getElementById(l.getAttribute('aria-controls'));
if(!i)return;
l.tabIndex=i.checked&&!i.disabled?0:-1;
l.setAttribute('aria-selected',String(i.checked));
l.dataset.state=i.checked?'active':'inactive';
if(p){
p.dataset.state=l.dataset.state;
if(!l.id)l.id=i.id+'-tab';
if(!p.hasAttribute('aria-labelledby'))p.setAttribute('aria-labelledby',l.id)
}
});
})
}
function key(e){
var l=e.target,k=e.key,t=l.closest('[role=tablist]');
if(e.defaultPrevented||e.isComposing||!t||!t.closest('[data-kz=tabs]')||!l.matches('label[role=tab]'))return;
if(k==='Enter'||k===' '){e.preventDefault();l.click();return}
var vertical=t.getAttribute('aria-orientation')==='vertical',rtl=getComputedStyle(l).direction==='rtl';
var list=tabs(t).filter(function(n){return !n.matches('[disabled],[aria-disabled=true]')&&n.getClientRects().length});
var i=list.indexOf(l),n=list.length;
if(i<0)return;
if(k==='Home')i=0;
else if(k==='End')i=n-1;
else if(k===(vertical?'ArrowDown':rtl?'ArrowLeft':'ArrowRight'))i++;
else if(k===(vertical?'ArrowUp':rtl?'ArrowRight':'ArrowLeft'))i--;
else return;
e.preventDefault();
if(t.dataset.loop==='false'&&(i<0||i>=n))return;
var next=list[(i+n)%n];
if(l.closest('[data-activation=manual]')){l.tabIndex=-1;next.tabIndex=0}
else next.click();
next.focus()
}
function click(e){
if(e.target.closest('[data-kz=tabs] label[disabled]'))e.preventDefault()
}
var observer=new MutationObserver(sync);
observer.observe(d.documentElement,{subtree:true,childList:true});
d.addEventListener('keydown',key);
d.addEventListener('click',click);
d.addEventListener('change',sync);
sync();
window.__krateTabs=function(){
observer.disconnect();
d.removeEventListener('keydown',key);
d.removeEventListener('click',click);
d.removeEventListener('change',sync);
window.__krateTabs=null
};
})();
