/** The query parameter that keeps the open conversation across a reload. */
export const CONVERSATION_PARAM = "c";

/** `href` with the open conversation recorded in it, or removed when there is none. */
export function withConversation(href: string, conversationId: string | null): string {
  const url = new URL(href);
  if (conversationId) url.searchParams.set(CONVERSATION_PARAM, conversationId);
  else url.searchParams.delete(CONVERSATION_PARAM);
  return `${url.pathname}${url.search}${url.hash}`;
}
