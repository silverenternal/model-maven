export class ApiError extends Error {
  constructor(message, report) {
    super(message);
    this.report = report;
  }
}

export async function bootstrap() {
  const token = new URLSearchParams(location.hash.slice(1)).get("session");
  if (!token) return;
  const response = await fetch("/api/session", {
    method: "POST", body: JSON.stringify({ token }),
    headers: { "content-type": "application/json" },
  });
  if (!response.ok) throw new ApiError("LOCAL_SESSION_REQUIRED");
  history.replaceState(null, "", location.pathname + location.search);
}

export async function workspace(request) {
  const response = await fetch("/api/workspace", request ? {
    method: "POST", body: JSON.stringify(request), headers: { "content-type": "application/json" },
  } : undefined);
  const report = await response.json().catch(() => null);
  if (!response.ok || report?.status !== "success") {
    const code = report?.diagnostics?.[0];
    if (response.status === 403) throw new ApiError("LOCAL_SESSION_REQUIRED", report);
    throw new ApiError(code?.message || "The request failed (" + response.status + ").", report);
  }
  return report.data;
}
