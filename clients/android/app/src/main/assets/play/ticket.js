// The browser ticket the app hands the page. url and token open the session's
// picture and input: neither is put into an error, a log or the document.

export function readTicket(json) {
  let ticket = null;
  try {
    ticket = JSON.parse(json);
  } catch { /* No ticket. */ }
  if (!ticket || typeof ticket.url !== "string" || typeof ticket.cert_hash !== "string") return null;
  let url = null;
  try {
    url = new URL(ticket.url);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" || url.pathname !== "/stream" || !/^[0-9a-f]{64}$/.test(ticket.cert_hash)) return null;
  const certHash = new Uint8Array(32);
  for (let i = 0; i < 32; i++) certHash[i] = parseInt(ticket.cert_hash.slice(i * 2, i * 2 + 2), 16);
  return { sandbox: String(ticket.sandbox || ""), url: ticket.url, certHash, address: url.host };
}
