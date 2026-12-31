import { createContext } from "react";

/** Opens the sign-in on top of what's there. Null where there is no way to: signed out, or in
 *  setup, which has its own button. */
export const SignInAgain = createContext<(() => void) | null>(null);
