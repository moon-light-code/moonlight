import type { LogLevel } from './types'

// The runtime writes every tracing line to stderr, so the stream alone does
// not say whether a line is an error. The level follows the timestamp.
const HEADER = /^\d{4}-\d{2}-\d{2}T\S+\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s/

// Long reports continue on lines indented two spaces and keep the level of the
// stderr line above. Anything else without a level (a panic or a crash report)
// is an error.
export function stderrLevel(text: string, previous: LogLevel): LogLevel {
  const level = text.match(HEADER)?.[1]
  if (level) return level === 'ERROR' ? 'ERR' : level as LogLevel
  return text.startsWith('  ') ? previous : 'ERR'
}
