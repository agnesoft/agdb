import type { Download } from "@playwright/test";

/** Reads the text of a downloaded file, without the byte order mark. */
export const downloadText = async (file: Download) => {
  const chunks: BlobPart[] = [];
  for await (const chunk of await file.createReadStream()) chunks.push(chunk);
  return (await new Blob(chunks).text()).replace(/^\uFEFF/, "");
};
