/** The query parameter that keeps the open conversation across a reload. */
export const CONVERSATION_PARAM = "c";

/** `href` with the open conversation recorded in it, or removed when there is none. */
export function withConversation(href: string, conversationId: string | null): string {
  const url = new URL(href);
  if (conversationId) url.searchParams.set(CONVERSATION_PARAM, conversationId);
  else url.searchParams.delete(CONVERSATION_PARAM);
  return `${url.pathname}${url.search}${url.hash}`;
}

/** The query parameter that carries a question into the prompt box, from a link. */
export const QUESTION_PARAM = "q";

/** A link that opens the app with `question` waiting in the prompt box, unsent. */
export function askHref(question: string): string {
  return `/dashboard/?${new URLSearchParams({ [QUESTION_PARAM]: question })}`;
}

/** `href` without the question, once it has been put in the box. */
export function withoutQuestion(href: string): string {
  const url = new URL(href);
  url.searchParams.delete(QUESTION_PARAM);
  return `${url.pathname}${url.search}${url.hash}`;
}
