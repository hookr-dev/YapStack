import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

export type UpdateStatus =
  | { available: false }
  | { available: true; version: string; body: string | undefined };

export interface DownloadProgress {
  contentLength: number | undefined;
  downloaded: number;
}

export async function checkForUpdate(): Promise<UpdateStatus> {
  const update = await check();
  if (!update) return { available: false };
  return {
    available: true,
    version: update.version,
    body: update.body ?? undefined,
  };
}

/** An update downloaded in the background, held until the user restarts. */
let downloaded: Update | null = null;

/** Downloads the latest update without installing it, so the restart that
 *  installs it is quick. A version already downloaded is not fetched again.
 *  Returns the version, or null when there is none. */
export async function downloadUpdate(): Promise<{ version: string; body: string | undefined } | null> {
  const update = await check();
  if (!update) return null;
  if (downloaded?.version !== update.version) {
    await update.download();
    downloaded = update;
  }
  return { version: update.version, body: update.body ?? undefined };
}

/** Installs what {@link downloadUpdate} fetched and restarts. */
export async function installDownloadedUpdate(): Promise<void> {
  if (!downloaded) throw new Error("No downloaded update");
  await downloaded.install();
  await relaunch();
}

export async function downloadAndInstallUpdate(
  onProgress?: (progress: DownloadProgress) => void,
): Promise<void> {
  const update = await check();
  if (!update) throw new Error("No update available");

  let downloaded = 0;
  let totalLength: number | undefined;
  await update.downloadAndInstall((event) => {
    if (event.event === "Started") {
      downloaded = 0;
      totalLength = event.data.contentLength ?? undefined;
      onProgress?.({ contentLength: totalLength, downloaded: 0 });
    } else if (event.event === "Progress") {
      downloaded += event.data.chunkLength;
      onProgress?.({ contentLength: totalLength, downloaded });
    } else if (event.event === "Finished") {
      onProgress?.({ contentLength: totalLength, downloaded });
    }
  });

  await relaunch();
}
