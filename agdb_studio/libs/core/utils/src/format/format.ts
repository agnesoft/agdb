/** Bytes in 1024-based units, named as such (KiB, not KB). */
export const formatBytes = (bytes: number): string => {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const k = 1024;
  const i = Math.min(
    Math.floor(Math.log(bytes) / Math.log(k)),
    units.length - 1,
  );
  const value = bytes / Math.pow(k, i);
  return `${value.toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
};

export const formatTimestamp = (epochSeconds: number): string => {
  return new Date(epochSeconds * 1000).toLocaleString();
};

export const formatAgent = (agent: string): string => {
  if (!agent) return "(unknown)";
  if (agent.length < 30) return agent;
  if (agent.includes("Edg/")) return "Edge";
  if (agent.includes("OPR/") || agent.includes("Opera/")) return "Opera";
  if (agent.includes("Firefox/")) return "Firefox";
  if (agent.includes("Chrome/")) return "Chrome";
  if (agent.includes("Safari/")) return "Safari";
  return agent.split(/[\s/]/)[0] || "(unknown)";
};

export const formatUptime = (totalSeconds: number): string => {
  totalSeconds = Math.floor(totalSeconds);
  const days = Math.floor(totalSeconds / 86400);
  const hours = Math.floor((totalSeconds % 86400) / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  const parts: string[] = [];
  if (days > 0) parts.push(`${days}d`);
  if (hours > 0) parts.push(`${hours}h`);
  if (minutes > 0) parts.push(`${minutes}m`);
  if (parts.length === 0 || seconds > 0) parts.push(`${seconds}s`);
  return parts.join(" ");
};
