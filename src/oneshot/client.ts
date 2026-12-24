/**
 * Minimal OpenAI-compatible chat-completions client for the one-shot runner.
 *
 * Exactly one POST {baseUrl}/chat/completions per call: messages [system, user],
 * no tools/tool_choice. Never logs or embeds the API key in errors.
 */
export interface OneshotChatMessage {
  role: 'system' | 'user';
  content: string;
}

export interface ChatCompletionRequest {
  baseUrl: string;
  apiKey: string;
  model: string;
  messages: [OneshotChatMessage, OneshotChatMessage];
  reasoningEffort?: string;
  timeoutMs: number;
}

export interface ChatCompletionResponse {
  content: string;
  usage: unknown;
}

export class OneshotModelError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'OneshotModelError';
  }
}

const MAX_ERROR_BODY_CHARS = 300;

function clipErrorBody(text: string): string {
  const normalized = text.replace(/\s+/g, ' ').trim();
  return normalized.length > MAX_ERROR_BODY_CHARS
    ? normalized.slice(0, MAX_ERROR_BODY_CHARS)
    : normalized;
}

function extractAssistantContent(payload: unknown): string {
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return '';
  const choices = (payload as Record<string, unknown>).choices;
  if (!Array.isArray(choices) || choices.length === 0) return '';
  const first = choices[0];
  if (!first || typeof first !== 'object' || Array.isArray(first)) return '';
  const message = (first as Record<string, unknown>).message;
  if (!message || typeof message !== 'object' || Array.isArray(message)) return '';
  const content = (message as Record<string, unknown>).content;
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    return content
      .map((part) => {
        if (typeof part === 'string') return part;
        if (part && typeof part === 'object' && !Array.isArray(part)) {
          const text = (part as Record<string, unknown>).text;
          if (typeof text === 'string') return text;
        }
        return '';
      })
      .join('');
  }
  return '';
}

function chatEndpoint(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, '');
  return `${trimmed}/chat/completions`;
}

/** POST one chat completion and return assistant content + raw `usage`. */
export async function requestChatCompletion(
  req: ChatCompletionRequest,
): Promise<ChatCompletionResponse> {
  const url = chatEndpoint(req.baseUrl);
  if (!url.startsWith('http://') && !url.startsWith('https://')) {
    throw new OneshotModelError(`invalid base URL: ${req.baseUrl}`);
  }
  const body: Record<string, unknown> = {
    model: req.model,
    messages: req.messages,
  };
  if (req.reasoningEffort) body.reasoning_effort = req.reasoningEffort;

  const controller = new AbortController();
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    controller.abort();
  }, req.timeoutMs);

  try {
    let res: Response;
    try {
      res = await fetch(url, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${req.apiKey}`,
        },
        body: JSON.stringify(body),
        signal: controller.signal,
      });
    } catch (err) {
      if (timedOut) {
        throw new OneshotModelError(`model request timed out after ${req.timeoutMs}ms`);
      }
      const message = err instanceof Error ? err.message : String(err);
      throw new OneshotModelError(`model request failed: ${message}`);
    }

    let text: string;
    try {
      text = await res.text();
    } catch (err) {
      if (timedOut) {
        throw new OneshotModelError(`model request timed out after ${req.timeoutMs}ms`);
      }
      const message = err instanceof Error ? err.message : String(err);
      throw new OneshotModelError(`model response read failed: ${message}`);
    }

    if (!res.ok) {
      const snippet = clipErrorBody(text);
      throw new OneshotModelError(
        snippet.length > 0 ? `model HTTP ${res.status}: ${snippet}` : `model HTTP ${res.status}`,
      );
    }

    let payload: unknown;
    try {
      payload = JSON.parse(text);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      throw new OneshotModelError(`model response was not valid JSON: ${message}`);
    }
    const content = extractAssistantContent(payload);
    const usage =
      payload && typeof payload === 'object' && !Array.isArray(payload)
        ? (payload as Record<string, unknown>).usage
        : undefined;
    return { content, usage };
  } catch (err) {
    if (err instanceof OneshotModelError) throw err;
    if (timedOut) {
      throw new OneshotModelError(`model request timed out after ${req.timeoutMs}ms`);
    }
    const message = err instanceof Error ? err.message : String(err);
    throw new OneshotModelError(`model request failed: ${message}`);
  } finally {
    clearTimeout(timer);
  }
}

export function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
