const v = 1;
const key = 'k';
export class C {
  [key] = v;
  static s = v;
  static {
    const v = 2;
    console.log(v);
  }
  get g() {
    const v = 3;
    return v;
  }
  set g(v: number) {}
  constructor(private v: number, public key: string) {}
}
