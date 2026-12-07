// @vitest-environment node
import { RuleTester } from "eslint";
import plugin from "./index.js";

const ruleTester = new RuleTester({
  languageOptions: { parserOptions: { ecmaFeatures: { jsx: true } } },
});
const { rules } = plugin;

ruleTester.run("no-raw-color", rules["no-raw-color"], {
  valid: [
    `<div className="bg-background text-foreground" />`,
    `<div style={{ color: "var(--primary)" }} />`,
    `const glow = "shadow-primary/50";`,
    `const anchor = "#section";`,
    `const label = "rgb() is a CSS function";`,
  ],
  invalid: [
    { code: `<div className="bg-[#ff0000]" />`, errors: [{ messageId: "rawColor" }] },
    { code: `<div style={{ color: "#fff" }} />`, errors: [{ messageId: "rawColor" }] },
    { code: `<div style={{ background: "rgba(0, 0, 0, 0.5)" }} />`, errors: [{ messageId: "rawColor" }] },
    { code: `<div className={cn("p-2", on && "text-[hsl(0_0%_50%)]")} />`, errors: [{ messageId: "rawColor" }] },
    { code: "<div className={`p-2 ${x} border-[#abc]`} />", errors: [{ messageId: "rawColor" }] },
    { code: `cn("ring-1", "hsl(10 20% 30%)")`, errors: [{ messageId: "rawColor" }] },
    {
      code: `const glow = "shadow-[0_0_12px_rgba(239,68,68,0.5)]";`,
      errors: [{ messageId: "rawColor" }],
    },
  ],
});

ruleTester.run("no-tiny-text", rules["no-tiny-text"], {
  valid: [
    `<span className="text-[11px]" />`,
    `<span className="text-[15px] text-xs" />`,
    `const cls = "leading-[10px]";`,
    `const cls = "max-text-[9px]";`,
  ],
  invalid: [
    {
      code: `<span className="text-[10px] uppercase" />`,
      errors: [{ messageId: "tinyText", data: { size: "10" } }],
    },
    {
      code: `const variant = "md:text-[9px]";`,
      errors: [{ messageId: "tinyText", data: { size: "9" } }],
    },
    {
      code: "const cls = `text-[10.5px] ${x}`;",
      errors: [{ messageId: "tinyText", data: { size: "10.5" } }],
    },
    {
      code: `const cls = "text-[9px] sm:text-[10px]";`,
      errors: [
        { messageId: "tinyText", data: { size: "9" } },
        { messageId: "tinyText", data: { size: "10" } },
      ],
    },
  ],
});

ruleTester.run("no-raw-error-toast", rules["no-raw-error-toast"], {
  valid: [
    `toast.error("Couldn't save the note");`,
    `toast.error("Couldn't save the note", { description: err.message });`,
    `toast.success(err.message);`,
    `notify.error(err.message);`,
    // Known limit: a title read through a variable is not traced.
    `const m = err.message; toast.error(m);`,
  ],
  invalid: [
    { code: `toast.error(err.message);`, errors: [{ messageId: "rawErrorToast" }] },
    { code: `toast.error("Update failed: " + e.message);`, errors: [{ messageId: "rawErrorToast" }] },
    { code: "toast.error(`Sync failed: ${error.message}`);", errors: [{ messageId: "rawErrorToast" }] },
    {
      code: `toast.error(e instanceof Error ? e.message : String(e));`,
      errors: [{ messageId: "rawErrorToast" }],
    },
  ],
});

ruleTester.run("require-disable-reason", rules["require-disable-reason"], {
  valid: [
    `// eslint-disable-next-line no-console -- the logger is not ready yet\nconsole.log(1);`,
    `/* eslint-disable no-console -- a CLI script */`,
    `// eslint-enable no-console`,
    `// the eslint-disable syntax is documented upstream`,
  ],
  invalid: [
    {
      code: `// eslint-disable-next-line no-console\nconsole.log(1);`,
      errors: [{ messageId: "missingReason", line: 1 }],
    },
    { code: `foo(); // eslint-disable-line no-console`, errors: [{ messageId: "missingReason" }] },
    { code: `/* eslint-disable no-console */`, errors: [{ messageId: "missingReason" }] },
  ],
});
