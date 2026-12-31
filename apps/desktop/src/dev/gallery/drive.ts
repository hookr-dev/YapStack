// Clicks and types a gallery state to where it is only reached so.

export async function until<T>(find: () => T | null | undefined): Promise<T> {
  for (const end = Date.now() + 10_000; ; ) {
    const found = find();
    if (found) return found;
    if (Date.now() > end) throw new Error(`Never got there: ${find}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

export const button = (name: string) =>
  until(() =>
    [...document.querySelectorAll("button")].find(
      (b) => !b.disabled && (b.getAttribute("aria-label") ?? b.textContent?.trim()) === name,
    ),
  );
export const click = async (name: string) => (await button(name)).click();
export const heading = (text: string) =>
  until(() =>
    [...document.querySelectorAll("[data-slot=dialog-title]")].find((h) => h.textContent === text),
  );

export async function type(selector: string, text: string) {
  const input = await until(() => document.querySelector<HTMLInputElement>(selector));
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}
