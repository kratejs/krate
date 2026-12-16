import def, { named, other as alias } from './mod';
import * as ns from './ns';
export function f(def: number, named: number, alias: number, ns: number) {
  return def + named + alias + ns;
}
export const g = () => [def, named, alias, ns];
