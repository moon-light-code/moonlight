import { state } from './state'

// The backend validates folders, but does not inspect a cache at startup.
// Only a completed, non-legacy run for these inputs can establish readiness.
function preparationPaths(): string {
  const { gameDir, larpExe, dataDir, cacheDir, shaderReplace } = state.config.paths
  return JSON.stringify([gameDir, larpExe, dataDir, cacheDir, shaderReplace])
}

function preparationInputs(): string {
  const effects = ['depth_of_field', 'vignette', 'aim_vignette', 'dark_edges', 'heat_haze']
  return JSON.stringify([preparationPaths(), state.config.launch.prepareMode,
    ...effects.map(key => state.values[key])])
}

let activeInputs: string | undefined
let preparedInputs: string | undefined
let launchAfter = false

function shadersReady(): boolean {
  return !!preparedInputs && preparedInputs === preparationInputs()
}

function playWhenDone(): boolean {
  return launchAfter
}

function setPlayWhenDone(value: boolean): void {
  launchAfter = value
}

// Capture the inputs passed to start_process, before its first status event.
// A rejected request must leave the previous successful run intact.
function requestPreparation(playAfter: boolean | undefined): void {
  activeInputs = playAfter === undefined ? undefined : preparationInputs()
  launchAfter = playAfter ?? false
}

function beginPreparation(): void {
  // A launcher attaching to an already active process has no local request.
  activeInputs ??= preparationInputs()
  preparedInputs = undefined
}

// Consume the one-shot request even on cancellation, failure or a path change.
function finishPreparation(): boolean {
  const inputs = activeInputs
  activeInputs = undefined
  const requested = launchAfter
  launchAfter = false
  const status = state.process
  if (!inputs || !status || status.active || status.kind !== 'shaders' || status.cancelled ||
      status.failed || state.stopping || state.shaderStats.compatibility ||
      status.message === 'Shader translation finished in compatibility mode') return false
  const { done, total } = state.shaderStats
  if (total != null && (!total || done == null || done < total)) return false
  if (inputs !== preparationInputs()) return false
  if (state.shaderStats.newlyTranslated != null) preparedInputs = inputs
  return requested && state.ready && !state.cacheWrite && (!state.cacheEdit || state.cacheEdit.value === state.config.paths.cacheDir)
}

export { preparationInputs, requestPreparation, beginPreparation, finishPreparation, playWhenDone, setPlayWhenDone, shadersReady }
