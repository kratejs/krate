export function plot() {
  const surface = document.createElement('canvas');
  return surface.getContext('webgl') === null ? 'Sales by month' : 'WebGL';
}
