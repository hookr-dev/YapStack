const COLOR = /#[0-9a-fA-F]{3,8}\b|(?<![a-zA-Z])(?:rgb|hsl)a?\(/;
const ARBITRARY_COLOR = /-\[[^\]]*?(?:#[0-9a-fA-F]{3,8}\b|(?<![a-zA-Z])(?:rgb|hsl)a?\()/;
const STYLING_ATTRIBUTES = new Set(["className", "style"]);
const CLASS_HELPERS = new Set(["cn", "clsx", "cva", "twMerge"]);

function inStylingContext(ancestors) {
  return ancestors.some(
    (node) =>
      (node.type === "JSXAttribute" && STYLING_ATTRIBUTES.has(node.name.name)) ||
      (node.type === "CallExpression" &&
        node.callee.type === "Identifier" &&
        CLASS_HELPERS.has(node.callee.name)),
  );
}

/** @type {import("eslint").Rule.RuleModule} */
export default {
  meta: {
    type: "suggestion",
    docs: {
      description:
        "Disallow hex, rgb() and hsl() colour literals in class and style strings; use the tokens in index.css",
    },
    messages: {
      rawColor: "Raw colour literal. Use a colour token from index.css instead.",
    },
    schema: [],
  },
  create(context) {
    // A Tailwind arbitrary colour (`shadow-[0_0_4px_rgba(…)]`) is a class
    // wherever the string lives, so it is flagged even outside className.
    function check(node, text) {
      if (ARBITRARY_COLOR.test(text)) {
        context.report({ node, messageId: "rawColor" });
      } else if (COLOR.test(text) && inStylingContext(context.sourceCode.getAncestors(node))) {
        context.report({ node, messageId: "rawColor" });
      }
    }
    return {
      Literal(node) {
        if (typeof node.value === "string") check(node, node.value);
      },
      TemplateElement(node) {
        check(node, node.value.raw);
      },
    };
  },
};
