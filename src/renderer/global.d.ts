import type { DesktopApi } from '../shared/contracts/desktop'

type RendererDesktopApi = DesktopApi & Readonly<{
  library: DesktopApi['library'] & Readonly<{
    importDroppedImages: (
      files: ReadonlyArray<File>,
    ) => ReturnType<DesktopApi['library']['importImages']>
    importDroppedVideos: (
      files: ReadonlyArray<File>, remoteUrls: ReadonlyArray<string>,
    ) => ReturnType<DesktopApi['library']['importVideos']>
  }>
}>

declare global {
  const __APP_VERSION__: string

  interface Window {
    desktop?: RendererDesktopApi
  }
}

export {}
