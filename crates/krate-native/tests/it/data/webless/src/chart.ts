export function chart() {
  const context = document.createElement('canvas').getContext('2d');
  return context === null ? 'Table' : 'Chart';
}
