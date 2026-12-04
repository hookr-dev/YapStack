import noRawColor from "./no-raw-color.js";
import noRawErrorToast from "./no-raw-error-toast.js";
import noTinyText from "./no-tiny-text.js";
import requireDisableReason from "./require-disable-reason.js";

export default {
  meta: { name: "yapstack" },
  rules: {
    "no-raw-color": noRawColor,
    "no-raw-error-toast": noRawErrorToast,
    "no-tiny-text": noTinyText,
    "require-disable-reason": requireDisableReason,
  },
};
