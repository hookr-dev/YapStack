function readsMessage(node) {
  if (!node || typeof node.type !== "string") return false;
  if (
    node.type === "MemberExpression" &&
    !node.computed &&
    node.property.type === "Identifier" &&
    node.property.name === "message"
  ) {
    return true;
  }
  return Object.entries(node).some(
    ([key, child]) =>
      key !== "parent" &&
      (Array.isArray(child) ? child.some(readsMessage) : readsMessage(child)),
  );
}

/** @type {import("eslint").Rule.RuleModule} */
export default {
  meta: {
    type: "suggestion",
    docs: {
      description:
        "Disallow toast.error() titles built from a raw error .message; write a plain sentence and put the detail behind Details",
    },
    messages: {
      rawErrorToast:
        "toast.error() title reads an error's .message. Write a plain sentence and move the raw detail out of the title.",
    },
    schema: [],
  },
  create(context) {
    return {
      CallExpression(node) {
        const { callee } = node;
        if (
          callee.type === "MemberExpression" &&
          !callee.computed &&
          callee.object.type === "Identifier" &&
          callee.object.name === "toast" &&
          callee.property.name === "error" &&
          readsMessage(node.arguments[0])
        ) {
          context.report({ node, messageId: "rawErrorToast" });
        }
      },
    };
  },
};
