import veloxBridge from 'libvelox_ohos_bridge.so';
import { VELOX_DARK_PALETTE, VELOX_RADII } from '../theme/VeloxTheme.generated';

const HDR_MODES: string[] = ['auto', 'pq', 'hlg', 'sdr'];

@Entry
@Component
struct Index {
  private readonly xComponentId: string = 'velox_mpv_surface';
  @State mediaPath: string = '';
  @State hdrModeIndex: number = 0;
  @State hdrStatus: string = 'Waiting for XComponent surface';
  @State isPlaying: boolean = false;

  aboutToDisappear(): void {
    veloxBridge.shutdown();
  }

  private refreshHdrStatus(): void {
    this.hdrStatus = veloxBridge.getHdrStatus();
  }

  private openCurrentPath(): void {
    const trimmed = this.mediaPath.trim();
    if (trimmed.length === 0) {
      return;
    }
    this.isPlaying = veloxBridge.openFile(trimmed);
    this.refreshHdrStatus();
  }

  private cycleHdrMode(): void {
    this.hdrModeIndex = (this.hdrModeIndex + 1) % HDR_MODES.length;
    veloxBridge.setHdrMode(HDR_MODES[this.hdrModeIndex]);
    this.refreshHdrStatus();
  }

  build() {
    Stack({ alignContent: Alignment.Center }) {
      // Dedicated hardware surface for libmpv (vo=gpu-next, OHNativeWindow HDR).
      XComponent({
        id: this.xComponentId,
        type: XComponentType.SURFACE,
        libraryname: 'velox_ohos_bridge',
      })
        .onLoad(() => {
          this.refreshHdrStatus();
        })
        .onDestroy(() => {
          veloxBridge.stop();
          this.isPlaying = false;
        })
        .width('100%')
        .height('100%')

      // Translucent ArkUI HUD composited above the HDR video surface.
      Column() {
        Row({ space: 12 }) {
          Text('Velox')
            .fontSize(22)
            .fontWeight(FontWeight.Bold)
            .fontColor(VELOX_DARK_PALETTE.text)
          Blank()
          Text(this.hdrStatus)
            .fontSize(12)
            .fontWeight(FontWeight.Medium)
            .fontColor(VELOX_DARK_PALETTE.text)
            .backgroundColor(VELOX_DARK_PALETTE.glassTint)
            .borderRadius(VELOX_RADII.segment)
            .padding({ left: 12, right: 12, top: 6, bottom: 6 })
        }
        .width('100%')
        .padding({ left: 24, right: 24, top: 20 })

        Blank()

        Column({ space: 12 }) {
          Row({ space: 8 }) {
            TextInput({
              placeholder: 'Media path or URL (HDR10 / HLG / Dolby Vision)',
              text: this.mediaPath,
            })
              .layoutWeight(1)
              .fontColor(VELOX_DARK_PALETTE.text)
              .placeholderColor(VELOX_DARK_PALETTE.dimText)
              .backgroundColor(VELOX_DARK_PALETTE.glassTint)
              .onChange((value: string) => {
                this.mediaPath = value;
              })

            Button('Open')
              .onClick(() => this.openCurrentPath())
          }

          Row({ space: 10 }) {
            Button('-10s')
              .onClick(() => {
                veloxBridge.seekRelative(-10);
              })
            Button(this.isPlaying ? 'Play / Pause' : 'Pause')
              .onClick(() => {
                veloxBridge.togglePause();
                this.refreshHdrStatus();
              })
            Button('+10s')
              .onClick(() => {
                veloxBridge.seekRelative(10);
              })
            Button(`HDR: ${HDR_MODES[this.hdrModeIndex].toUpperCase()}`)
              .onClick(() => this.cycleHdrMode())
          }
        }
        .width('100%')
        .padding({ left: 24, right: 24, bottom: 24 })
      }
      .width('100%')
      .height('100%')
    }
    .width('100%')
    .height('100%')
    .backgroundColor(VELOX_DARK_PALETTE.background)
  }
}
