@Entry
@Component
struct Index {
  private readonly xComponentId: string = 'velox_mpv_surface';

  build() {
    Stack({ alignContent: Alignment.Center }) {
      // Dedicated hardware surface for libmpv (vo=gpu-next, OHNativeWindow HDR).
      XComponent({
        id: this.xComponentId,
        type: XComponentType.SURFACE,
        libraryname: 'velox_ohos_bridge',
      })
        .width('100%')
        .height('100%')

      // Translucent ArkUI layer composited above the HDR video surface.
      Column({ space: 8 }) {
        Text('Velox')
          .fontSize(28)
          .fontWeight(FontWeight.Bold)
          .fontColor('#FFFFFF')
        Text('HarmonyOS NEXT native shell (ArkUI + XComponent OHNativeWindow HDR)')
          .fontSize(14)
          .fontColor('#B3FFFFFF')
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#000000')
  }
}
