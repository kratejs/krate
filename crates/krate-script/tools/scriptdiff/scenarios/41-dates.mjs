// Date and time fields, edited segment by segment.
const keys = (list) => list.split(' ').map((key) => ['key', key]);
export default [
  { name: 'dates: load', site: 'dates', page: 'index.html', steps: [] },
  { name: 'dates: typing and arrows', site: 'dates', page: 'index.html', steps: keys('Tab 0 3 0 7 2 0 2 6 ArrowLeft ArrowUp Backspace ArrowDown Tab Tab') },
  {
    name: 'dates: time with a step, date and time',
    site: 'dates',
    page: 'index.html',
    steps: [['click', '#date'], ...keys('Tab Tab Tab Tab 0 9 ArrowUp ArrowUp p Tab Tab ArrowUp Tab ArrowDown Tab Tab 1 1')],
  },
  {
    name: 'dates: month, week, readonly and reset',
    site: 'dates',
    page: 'index.html',
    steps: [
      ['eval', "document.getElementById('month').focus(), 1"],
      ...keys('m a y Tab 2 0 2 7 Tab Tab ArrowUp Tab ArrowUp Tab Tab ArrowUp Tab Tab Tab'),
      ['eval', "[...document.querySelectorAll('input')].map(i => i.value + '/' + i.defaultValue).join()"],
      ['eval', "document.getElementById('f').reset(), [...document.querySelectorAll('input')].map(i => i.value).join()"],
      ['eval', "document.getElementById('date').value = '2027-02-30', document.getElementById('date').value"],
      ['eval', "document.getElementById('time').value = '13:45', document.getElementById('time').value"],
    ],
  },
];
