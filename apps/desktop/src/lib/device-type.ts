import { isMac, isWindows } from "@/lib/utils";

/**
 * What this app stores in `recording_device_type`, or null where it runs on
 * neither. The full list is `yapstack_schema::DeviceType`; both are tested
 * against `crates/yapstack-schema/vectors/device_types.json`.
 */
export const thisDeviceType: "mac" | "windows" | null = isMac
  ? "mac"
  : isWindows
    ? "windows"
    : null;
