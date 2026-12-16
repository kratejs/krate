let v = 0;
export function run() {
  {
    let v = 1;
    {
      const v = 2;
      console.log(v);
    }
    console.log(v);
  }
  return v;
}
