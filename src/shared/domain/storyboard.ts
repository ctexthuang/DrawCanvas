import type { GenerateStoryboardRequest, StoryboardShot } from '../contracts/desktop'

export const MAX_STORYBOARD_DURATION = 60

export function storyboardDuration(shots: ReadonlyArray<StoryboardShot>): number {
  return shots.reduce((total, shot) => total + shot.durationSeconds, 0)
}

export function fitStoryboardDurations(shots: ReadonlyArray<StoryboardShot>): ReadonlyArray<StoryboardShot> {
  const total = storyboardDuration(shots)
  if (total <= MAX_STORYBOARD_DURATION) return shots
  const extraBudget = MAX_STORYBOARD_DURATION - shots.length
  const extraTotal = total - shots.length
  const shares = shots.map((shot) => (shot.durationSeconds - 1) * extraBudget / extraTotal)
  const durations = shares.map((share) => Math.floor(share) + 1)
  const remaining = MAX_STORYBOARD_DURATION - durations.reduce((sum, duration) => sum + duration, 0)
  const order = shares.map((share, index) => ({ index, fraction: share - Math.floor(share) }))
    .sort((left, right) => right.fraction - left.fraction || left.index - right.index)
  for (const { index } of order.slice(0, remaining)) durations[index] += 1
  return shots.map((shot, index) => ({ ...shot, durationSeconds: durations[index] }))
}

export function isStoryboardShot(value: unknown): value is StoryboardShot {
  return isRecord(value) && isText(value.id, 128) &&
    typeof value.index === 'number' && Number.isInteger(value.index) && value.index >= 1 && value.index <= 12 &&
    typeof value.title === 'string' && value.title.length <= 200 &&
    typeof value.prompt === 'string' && value.prompt.length <= 10_000 &&
    typeof value.durationSeconds === 'number' && Number.isInteger(value.durationSeconds) && value.durationSeconds >= 1 && value.durationSeconds <= MAX_STORYBOARD_DURATION
}

export function isGenerateStoryboardRequest(value: unknown): value is GenerateStoryboardRequest {
  if (!isRecord(value) || !isText(value.theme, 20_000) ||
      (value.modelKey !== undefined && !isText(value.modelKey, 400))) return false
  if (value.regenerateShot === undefined) return typeof value.shotCount === 'number' && Number.isInteger(value.shotCount) && value.shotCount >= 2 && value.shotCount <= 12
  const regeneration = value.regenerateShot
  if (value.shotCount !== 1 || !isRecord(regeneration) || !isText(regeneration.shotId, 128) ||
      !Array.isArray(regeneration.shots) || regeneration.shots.length < 1 || regeneration.shots.length > 12 ||
      !regeneration.shots.every(isStoryboardShot)) return false
  const shots = regeneration.shots
  return new Set(shots.map((shot) => shot.id)).size === shots.length &&
    shots.some((shot) => shot.id === regeneration.shotId) && storyboardDuration(shots) <= MAX_STORYBOARD_DURATION
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value && typeof value === 'object' && !Array.isArray(value))
}

function isText(value: unknown, maximum: number): value is string {
  return typeof value === 'string' && value.trim().length > 0 && value.length <= maximum && !value.includes('\0')
}
