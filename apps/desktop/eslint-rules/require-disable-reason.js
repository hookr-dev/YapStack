const DISABLE_DIRECTIVE = /^eslint-disable(?:-next-line|-line)?(?:\s|$)/;
const REASON = /\s--\s*\S/;

/** @type {import("eslint").Rule.RuleModule} */
export default {
  meta: {
    type: "suggestion",
    docs: {
      description: "Require a `-- reason` on every eslint-disable comment",
    },
    messages: {
      missingReason:
        "Say why the rule is disabled: append `-- <reason>` to the eslint-disable comment.",
    },
    schema: [],
  },
  create(context) {
    return {
      Program() {
        for (const comment of context.sourceCode.getAllComments()) {
          const text = comment.value.trim();
          if (DISABLE_DIRECTIVE.test(text) && !REASON.test(text)) {
            context.report({ loc: comment.loc, messageId: "missingReason" });
          }
        }
      },
    };
  },
};
