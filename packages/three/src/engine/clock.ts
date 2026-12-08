/**
 * The clock behind `state.clock`. It has the members of `THREE.Clock`, which
 * the react-three-fiber API exposes, but does not construct one: three r183
 * deprecated `THREE.Clock` in favour of `THREE.Timer`, whose API differs
 * (`update()`, `getElapsed()`), and logs a warning for every `new THREE.Clock()`.
 * Keeping the Clock surface keeps `clock.getElapsedTime()`, `clock.elapsedTime`
 * and `clock.getDelta()` working in app code on every supported three version.
 */
export class Clock {
  autoStart: boolean;
  startTime = 0;
  oldTime = 0;
  elapsedTime = 0;
  running = false;

  constructor(autoStart = true) {
    this.autoStart = autoStart;
  }

  start(): void {
    this.startTime = performance.now();
    this.oldTime = this.startTime;
    this.elapsedTime = 0;
    this.running = true;
  }

  stop(): void {
    this.getElapsedTime();
    this.running = false;
    this.autoStart = false;
  }

  getElapsedTime(): number {
    this.getDelta();
    return this.elapsedTime;
  }

  getDelta(): number {
    let diff = 0;
    if (this.autoStart && !this.running) {
      this.start();
      return 0;
    }
    if (this.running) {
      const now = performance.now();
      diff = (now - this.oldTime) / 1000;
      this.oldTime = now;
      this.elapsedTime += diff;
    }
    return diff;
  }
}
