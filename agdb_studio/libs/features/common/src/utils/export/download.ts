export const CSV_MIME = "text/csv;charset=utf-8";
export const JSON_MIME = "application/json;charset=utf-8";
export const TEXT_MIME = "text/plain;charset=utf-8";

/** Saves `content` as a file through the browser's downloads. */
export const downloadFile = (
  fileName: string,
  content: string,
  mime: string,
): void => {
  const url = URL.createObjectURL(new Blob([content], { type: mime }));
  const link = document.createElement("a");
  link.href = url;
  link.download = fileName;
  link.style.display = "none";
  document.body.appendChild(link);
  link.click();
  link.remove();
  // The download has started by now; the URL is no longer needed.
  setTimeout(() => URL.revokeObjectURL(url));
};

/** Saves `value` as a readable JSON file. */
export const downloadJson = (fileName: string, value: unknown): void =>
  downloadFile(fileName, JSON.stringify(value, null, 2), JSON_MIME);
