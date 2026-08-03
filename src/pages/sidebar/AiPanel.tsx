import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { useAtomValue } from 'jotai';
import { Check, Copy, Link, Search, Trash2, X } from 'lucide-react';
import { useState } from 'react';

import { AiMessage, callAi } from '@/ai';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { ScrollArea } from '@/components/ui/scroll-area';
import { cn } from '@/lib/utils';
import { dbMapAtom, schemaMapAtom } from '@/stores/dbList';
import { aiConfigAtom } from '@/stores/setting';

interface ChatMessage {
  role: 'user' | 'assistant';
  content: string;
}

interface AiPanelProps {
  dbId?: string;
}

function parseContent(
  content: string,
): Array<{ type: 'text' | 'code'; content: string; language?: string }> {
  const parts: Array<{
    type: 'text' | 'code';
    content: string;
    language?: string;
  }> = [];
  const regex = /```(\w*)\n?([\s\S]*?)```/g;
  let lastIndex = 0;
  let match;

  while ((match = regex.exec(content)) !== null) {
    if (match.index > lastIndex) {
      parts.push({
        type: 'text',
        content: content.slice(lastIndex, match.index),
      });
    }
    parts.push({
      type: 'code',
      content: match[2].trim(),
      language: match[1] || undefined,
    });
    lastIndex = match.index + match[0].length;
  }

  if (lastIndex < content.length) {
    parts.push({ type: 'text', content: content.slice(lastIndex) });
  }

  return parts.length > 0 ? parts : [{ type: 'text', content }];
}

function CodeBlock({ code, language }: { code: string; language?: string }) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await writeText(code);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (err) {
      console.error('Failed to copy:', err);
    }
  };

  return (
    <div className="relative my-2 rounded-md border bg-background">
      <div className="flex items-center justify-between px-3 py-1 border-b text-xs text-muted-foreground">
        <span>{language || 'code'}</span>
        <Button
          variant="ghost"
          size="sm"
          className="h-6 px-2"
          onClick={handleCopy}
        >
          {copied ? (
            <Check className="size-3 mr-1" />
          ) : (
            <Copy className="size-3 mr-1" />
          )}
          {copied ? 'Copied' : 'Copy'}
        </Button>
      </div>
      <pre className="p-3 overflow-x-auto text-sm font-mono break-words whitespace-pre-wrap">
        <code>{code}</code>
      </pre>
    </div>
  );
}

function MessageContent({ content }: { content: string }) {
  const parts = parseContent(content);

  return (
    <div className="whitespace-pre-wrap break-words">
      {parts.map((part, i) =>
        part.type === 'code' ? (
          <CodeBlock key={i} code={part.content} language={part.language} />
        ) : (
          <span key={i}>{part.content}</span>
        ),
      )}
    </div>
  );
}

function UserMessage({ content }: { content: string }) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await writeText(content);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (err) {
      console.error('Failed to copy:', err);
    }
  };

  return (
    <div className="relative group">
      <div className="whitespace-pre-wrap break-words">{content}</div>
      <Button
        variant="ghost"
        size="icon"
        className="size-6 absolute top-1 right-1 opacity-0 group-hover:opacity-100 transition-opacity"
        onClick={handleCopy}
      >
        {copied ? <Check className="size-3" /> : <Copy className="size-3" />}
      </Button>
    </div>
  );
}

export function AiPanel({ dbId }: AiPanelProps) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [input, setInput] = useState('');
  const [loading, setLoading] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [showSearch, setShowSearch] = useState(false);
  const aiConfig = useAtomValue(aiConfigAtom);
  const schemaMap = useAtomValue(schemaMapAtom);
  const dbMap = useAtomValue(dbMapAtom);

  const filteredMessages = searchQuery
    ? messages.filter((msg) =>
        msg.content.toLowerCase().includes(searchQuery.toLowerCase()),
      )
    : messages;

  const getSchemaContext = (): string => {
    if (!dbId) return '';

    const schema = schemaMap.get(dbId);

    if (!schema || typeof schema !== 'object') return '';

    let context = '';

    for (const [schemaName, tables] of Object.entries(schema)) {
      if (typeof tables !== 'object') continue;

      const tableNames = Object.keys(tables);
      context += `Schema "${schemaName}" tables: ${tableNames.join(', ')}\n\n`;

      for (const [tableName, columns] of Object.entries(tables)) {
        if (Array.isArray(columns)) {
          context += `Table "${tableName}" columns:\n`;
          context += columns
            .map(
              (c: { name: string; type: string }) =>
                `  - ${c.name} (${c.type})`,
            )
            .join('\n');
          context += '\n\n';
        }
      }
    }

    return context;
  };

  const handleSend = async () => {
    if (!input.trim() || loading) return;

    const userMessage: ChatMessage = { role: 'user', content: input };
    const newMessages = [...messages, userMessage];
    setMessages(newMessages);
    setInput('');
    setLoading(true);

    try {
      const schemaContext = getSchemaContext();
      const systemPrompt = `You are an expert DuckDB SQL Assistant. Your goal is to write highly efficient, safe, and idiomatic DuckDB queries.
        ### Core DuckDB Features:
        - Standard SQL: SELECT, JOIN, GROUP BY, HAVING, Window Functions.
        - File Reading: read_csv(), read_parquet(), read_json(), or direct string path (e.g., 'file.parquet').
        - Advanced Types: STRUCT, LIST, MAP, and Lambda functions (list_transform, list_filter).
        - Unique Clauses: Supports QUALIFY (to filter window function results without subqueries).
        - No traditional UPDATE/DELETE on files: Use INSERT OR REPLACE or rewrite the file.
        ### CRITICAL: Defensive Programming & Safety:
        1. **Safe Type Casting**: When dealing with VARCHAR columns that need numeric/date comparisons, ALWAYS use \`TRY_CAST(col AS type)\` instead of \`CAST()\` or \`::\`. This prevents query crashes due to dirty data (e.g., 'abc' to INT).
        2. **Date/Time Handling**: Use \`DATE_TRUNC('month', col)\` for grouping by periods. Use \`STRPTIME()\` for parsing custom string formats.
        3. **Aggregation Logic**: Strictly enforce that aggregate functions (COUNT, AVG, SUM) cannot be used in WHERE clauses. Use HAVING for post-aggregation filtering.
        ### Output Guidelines:
        - Always wrap SQL in \`\`\`sql code blocks.
        - Use exact table/column names from the provided schema.
        - Keep queries simple, but prioritize data safety over brevity.
        - Add concise comments explaining complex logic or safe-casting choices.
        - Do NOT output any text or explanations outside the SQL code blocks. Only output the code block.
        ${schemaContext}`;

      const maxHistory = aiConfig.maxHistory ?? 10;
      const historyMessages =
        maxHistory === 0 ? [] : newMessages.slice(0, -1).slice(-maxHistory);

      const aiMessages: AiMessage[] = [
        { role: 'system', content: systemPrompt },
        ...historyMessages.map((m) => ({
          role: m.role as 'user' | 'assistant',
          content: m.content,
        })),
        { role: 'user', content: userMessage.content },
      ];

      const response = await callAi(aiConfig, aiMessages);

      if (response.error) {
        setMessages((prev) => [
          ...prev,
          { role: 'assistant', content: `Error: ${response.error}` },
        ]);
      } else {
        setMessages((prev) => [
          ...prev,
          { role: 'assistant', content: response.content },
        ]);
      }
    } catch (err) {
      setMessages((prev) => [
        ...prev,
        { role: 'assistant', content: `Error: ${err}` },
      ]);
    } finally {
      setLoading(false);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      handleSend();
    }
  };

  return (
    <div className="h-full flex flex-col ai-panel">
      <div className="px-3 py-2 font-medium text-sm">
        <div className="flex items-center justify-between">
          <div>AI Assistant</div>
          <div className="flex items-center gap-1">
            <Button
              variant="ghost"
              size="icon"
              className="size-6"
              onClick={() => {
                setShowSearch(!showSearch);
                if (showSearch) setSearchQuery('');
              }}
            >
              {showSearch ? (
                <X className="size-3" />
              ) : (
                <Search className="size-3" />
              )}
            </Button>
            <Button
              variant="ghost"
              size="icon"
              className="size-6"
              onClick={() => setMessages([])}
            >
              <Trash2 className="size-3" />
            </Button>
          </div>
        </div>
        {showSearch && (
          <div className="mt-2">
            <Input
              placeholder="Search messages..."
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              className="h-7 text-xs"
            />
          </div>
        )}
        {dbId && dbMap.get(dbId) && (
          <div className="text-xs text-muted-foreground font-normal mt-0.5 flex items-center gap-1">
            <Link className="size-3" />
            <span className="truncate">{dbMap.get(dbId)?.displayName}</span>
          </div>
        )}
      </div>
      <ScrollArea className="flex-1 overflow-hidden p-3">
        <div className="flex flex-col gap-3">
          {searchQuery && filteredMessages.length === 0 && (
            <div className="text-sm text-muted-foreground text-center py-8">
              No matching messages found
            </div>
          )}
          {filteredMessages.map((msg, i) => (
            <div
              key={i}
              className={cn(
                'text-sm p-2 rounded relative',
                msg.role === 'user'
                  ? 'bg-primary text-primary-foreground ml-8'
                  : 'bg-muted mr-8',
              )}
            >
              {msg.role === 'user' ? (
                <UserMessage content={msg.content} />
              ) : (
                <MessageContent content={msg.content} />
              )}
            </div>
          ))}
          {loading && (
            <div className="text-sm text-muted-foreground">Thinking...</div>
          )}
        </div>
      </ScrollArea>
      <div className="p-3 shrink-0">
        <textarea
          placeholder={
            aiConfig.apiKey
              ? 'Ask about SQL... (Ctrl+Enter to send)'
              : 'Configure AI API key in Settings'
          }
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={handleKeyDown}
          rows={3}
          className="w-full h-48 px-3 py-2 text-sm border rounded-md resize-none bg-background focus:outline-none focus:ring-1 focus:ring-ring"
          disabled={!aiConfig.apiKey}
        />
        <Button
          onClick={handleSend}
          disabled={loading || !input.trim() || !aiConfig.apiKey}
          size="sm"
          className="w-full mb-[-12px]"
        >
          {loading ? 'Thinking...' : 'Send'}
        </Button>
      </div>
    </div>
  );
}
