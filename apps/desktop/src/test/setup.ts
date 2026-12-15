import "@testing-library/jest-dom/vitest";

// Polyfill ResizeObserver for react-resizable-panels in jsdom
(globalThis as Record<string, unknown>).ResizeObserver = class ResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
};

// Polyfill crypto.randomUUID for jsdom
if (!globalThis.crypto?.randomUUID) {
  let counter = 0;
  Object.defineProperty(globalThis, "crypto", {
    value: {
      ...globalThis.crypto,
      randomUUID: () => `00000000-0000-0000-0000-${String(++counter).padStart(12, "0")}`,
    },
    writable: true,
  });
}

// jsdom has no AnimationEvent, but jsdom 31's CSSStyleDeclaration (unlike 27's) knows the
// prefixed `WebkitAnimation` property. React picks the animation event names once, at
// load: with no AnimationEvent and a `WebkitAnimation` style it listens for
// `webkitAnimationEnd`, so `onAnimationEnd` never sees the standard `animationend` that
// fireEvent sends. Every webview we ship in has AnimationEvent, so give jsdom one too.
// This must run before react-dom loads, which is why it lives here.
if (typeof globalThis.AnimationEvent === "undefined") {
  class AnimationEventPolyfill extends Event {
    readonly animationName: string;
    readonly elapsedTime: number;
    readonly pseudoElement: string;
    constructor(type: string, init: AnimationEventInit = {}) {
      super(type, init);
      this.animationName = init.animationName ?? "";
      this.elapsedTime = init.elapsedTime ?? 0;
      this.pseudoElement = init.pseudoElement ?? "";
    }
  }
  Object.defineProperty(globalThis, "AnimationEvent", {
    value: AnimationEventPolyfill,
    writable: true,
    configurable: true,
  });
}
