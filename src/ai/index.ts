import { AiConfig } from '@/stores/setting';

export interface AiMessage {
  role: 'system' | 'user' | 'assistant';
  content: string;
}

export interface AiResponse {
  content: string;
  error?: string;
}

export async function callAi(
  config: AiConfig,
  messages: AiMessage[],
): Promise<AiResponse> {
  try {
    const { apiKey, baseUrl } = config;

    if (!apiKey) {
      return { content: '', error: 'API key is required' };
    }

    const endpoint = `${baseUrl.replace(/\/$/, '')}/chat/completions`;
    const headers = {
      'Content-Type': 'application/json',
      'Authorization': `Bearer ${apiKey}`,
    };

    const response = await fetch(endpoint, {
      method: 'POST',
      headers,
      body: JSON.stringify({
        model: config.model,
        messages,
        temperature: 0.7,
        max_tokens: 2048,
      }),
    });

    if (!response.ok) {
      const errorData = await response.text();
      return { content: '', error: `API error: ${response.status} - ${errorData}` };
    }

    const data = await response.json();
    const content = data?.choices?.[0]?.message?.content ?? '';

    return { content };
  } catch (error) {
    return { content: '', error: `Request failed: ${error}` };
  }
}
