// Shadow trees: slots, styles scoped to them, events across them, custom elements.
export default [
  { name: 'shadow: load', site: 'shadow', page: 'index.html', steps: [] },
  {
    name: 'shadow: slots, events and attributes',
    site: 'shadow',
    page: 'index.html',
    steps: [
      ['click', '#tabs button:nth-of-type(2)'],
      ['click', '#count'],
      ['eval', "document.getElementById('one').setAttribute('tone', 'cold'), 1"],
      ['eval', "document.querySelector('#one h3').removeAttribute('slot'), 1"],
      ['eval', "document.getElementById('two').append('now filled'), 1"],
      ['eval', "[...document.getElementById('one').shadowRoot.querySelectorAll('slot')].map(s => s.assignedNodes().length).join()"],
      ['eval', "[getComputedStyle(document.getElementById('one').shadowRoot.querySelector('header')).color, document.getElementById('count').shadowRoot, document.getElementById('declared').shadowRoot.querySelector('span').offsetHeight].join()"],
    ],
  },
];
