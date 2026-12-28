const q = matchMedia('(min-width: 1000px)');
console.log(q.matches, q.media, matchMedia('(prefers-color-scheme: dark)').matches, matchMedia('screen and (max-width: 500px)').matches);
q.addEventListener('change', (e) => console.log('change', e.matches));
