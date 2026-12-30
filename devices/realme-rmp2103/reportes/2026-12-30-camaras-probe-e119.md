# E119 - Probe de las dos camaras en mainline

- Fecha: 2026-12-30
- Autor: @vicentolabs
- Datos: devices/realme-rmp2103/datos/2026-12-30-e119-camaras-probe/

## Objetivo

Hacer que los dos sensores identificados en E118 (hi846 en i2c2 0x20 y
gc08a3 en i2c4 0x31) respondan en mainline antes de portar PHY CSI-2,
seninf, CAMSV y libcamera.

## Metodo

1. Se activaron en el kernel los drivers media y de sensores
   (config-additions: MEDIA_SUPPORT, VIDEO_DEV, V4L2_FWNODE, V4L2_ASYNC,
   V4L2_CCI_I2C, DVB_CORE, VIDEO_HI846, VIDEO_GC08A3) y se anadieron los
   nodos cam0/cam1 en el DTS con pinctrl de MCLK/reset, reguladores
   (vcama1/vcama2, vcamd, vcamio) y clocks 24/26 MHz.
2. E119: primer arranque. hi846 daba timeout de I2C (-110) y gc08a3 daba
   "endpoint node not found".
3. E119b: se puso pinctrl y pull-ups en i2c2/i2c4 y un nodo provisional
   csi-rx para que gc08a3 viera su endpoint. gc08a3 quedaba en deferred
   probe por /csi-rx; hi846 seguia con timeout -110 (y aviso de clock
   24 MHz frente a 25 MHz, no bloquea).
4. Diagnostico con modulos out-of-tree cargados desde /mnt (sin tocar el
   disco, que estaba lleno): i2c2/i2c4 no aceptaban casi ninguna escritura
   de registros (solo SLAVE_ADDR 0x04 e INTR_MASK 0x08), el DMA se
   programaba pero el controlador no generaba IRQ, y los registros tenian
   valores fijos que parecian timings viejos. Se probaron gates de reloj
   (infra_i2c2a/imm, infra_i2c4) y resets de infracfg: gates encendidos
   (clk_summary Y) y resets a 0, pero el timeout seguia igual.
5. Causa raiz: el dtbo de fabrica declara ch_offset_default = 0x100 (y
   ch_offset_ccu = 0x200) solo en i2c2, i2c3 e i2c4. Son controladores con
   una ventana de registros por canal: la del AP esta en base + 0x100 y la
   base es del arbitro/CCU. El driver mainline escribia en base + 0 y las
   escrituras se ignoraban. Un modulo confirmo que en base + 0x100 todas
   las escrituras se quedan, tambien con los gates apagados.
6. Arreglo: nueva propiedad DT mediatek,ch-offset leida en
   mtk_i2c_probe (parche 0008) y puesta a 0x100 en i2c2/i2c3/i2c4 en
   mt6768.dtsi (dentro del parche 0007). Para gc08a3 se quito el nodo
   provisional csi-rx y gc08a3_parse_fwnode usa FWNODE_GRAPH_DEVICE_DISABLED
   para no exigir un endpoint remoto disponible (parche 0009).

## Resultados (kernel E119e)

- hi846 2-0020: enlazado al driver hi846, "chip id 08 46 using 4 mipi
  lanes" (aviso de 24 frente a 25 MHz en el log, sin error).
- gc08a3 4-0031: enlazado al driver gc08a3.
- IRQ de i2c2 (SPI 107) contada, IRQ de i2c4 (SPI 109) contada.
- /sys/bus/i2c/devices: 2-0020 -> drivers/hi846, 4-0031 -> drivers/gc08a3.
- No hay /dev/v4l-subdev todavia: falta el driver receptor CSI (seninf)
  que registre los subdevs.

## Boots probados

- work-e119/boot-rmp2103-e119.img (primero, E119): timeout.
- work-e119b/boot-rmp2103-e119b.img (E119b): deferred por csi-rx.
- work-e119c/boot-rmp2103-e119c.img (sha256 d3ec12da...): offset de canal.
- work-e119d/boot-rmp2103-e119d.img (sha256 77c748ea...): sin csi-rx.
- work-e119e/boot-rmp2103-e119e.img (sha256 b4b10f05...): actual, ambos
  sensores enlazados.

## Que sigue

- Portar PHY CSI-2, seninf y CAMSV de MTK (base vpavlin/mt8183-camera y
  dtbo/DTS de fabrica) a MT6768.
- Anadir libcamera y libcamerasrc al rootfs/cache.
- Ajustar el clock de hi846 (24 vs 25 MHz) si molesta.
- Los dos sensores estan en Cheip OS; la captura real sigue pendiente.
