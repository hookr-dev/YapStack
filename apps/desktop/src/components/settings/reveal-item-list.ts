import { createContext } from "react";

/// The `data-setting-id` of the item list Settings search is landing in, or
/// null. That list opens the item a search would most likely mean (its
/// default, else its first) so the panel can focus the matching field.
export const RevealItemList = createContext<string | null>(null);
