const MIN_PX = 11;
const ARBITRARY_TEXT_PX = /(?<![\w-])text-\[(\d+(?:\.\d+)?)px\]/g;

/** @type {import("eslint").Rule.RuleModule} */
export default {
  meta: {
    type: "suggestion",
    docs: {
      description: `Disallow arbitrary Tailwind font sizes below ${MIN_PX}px`,
    },
    messages: {
      tinyText: `text-[{{size}}px] is below the ${MIN_PX}px type floor. Use text-[${MIN_PX}px] or a scale size.`,
    },
    schema: [],
  },
  create(context) {
    function check(node, text) {
      for (const [, size] of text.matchAll(ARBITRARY_TEXT_PX)) {
        if (Number(size) < MIN_PX) {
          context.report({ node, messageId: "tinyText", data: { size } });
        }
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
