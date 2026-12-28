localStorage.setItem('a', 1);
localStorage.b = 'two';
console.log(localStorage.getItem('a'), localStorage.length, Object.keys(localStorage).join(","), localStorage.getItem('none'));
delete localStorage.a;
console.log(localStorage.length, sessionStorage.length);
const u = new URL('/x/y?q=1&q=2#h', 'https://example.com:8080/base');
console.log(u.href, u.port, u.pathname, u.searchParams.getAll('q').join('+'));
u.searchParams.set('r', 'a b');
console.log(u.search);
