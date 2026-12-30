# Lumia 636 (`microsoft-moneypenny-lte`)

RM-1027: MSM8926 (Snapdragon 400, four Cortex-A7), 1 GB RAM, Adreno 305,
480×854. It is the Lumia 630/635/636/638 board ("moneypenny") on the SoC of
the Lumia 735, so it runs the 735's kernel, BootShim and lk1st unchanged;
only the device tree is its own. Status: **port**. Checked on 0.6.35
(Dec 10–12) and on 0.6.46 with the maintainer's full 636 stack (Dec 15–25).
A plain official 0.6.46 image with only this folder has not been re-tested
after Dec 12.

**Maintainer:** `ozero` has one RM-1027 and tests new builds on it; it is not
possible to promise testing every release, other units or other carriers.
Anyone with a 636 is welcome to help or take it over.

Items marked **(stack)** were checked on the maintainer's full 636 stack;
they need shared system/kernel changes not in this pull request yet and will
come in their own pull requests. Shared fixes already in 0.6.46: panel real
size (#180), Kionix mount matrix (#181), alarm/timer screen wake (#185),
browser tab sizing (#182), Wi-Fi password as the phone user, and Bluetooth
media audio routing.

| Works | Checked on (2026) |
|---|---|
| Display, 480×854, GPU | 0.6.34 (Dec 10), 0.6.35 (Dec 12), 0.6.46 stack (Dec 25) |
| Touch (Synaptics, I2C5), four cores | 0.6.34, 0.6.35, 0.6.46 stack |
| USB network, SSH | 0.6.34, 0.6.46 stack |
| Auto-rotate (KX022) | 0.6.34, 0.6.35, 0.6.46 stack |
| Charging; battery level from the voltage, as on the 735 | 0.6.34, 0.6.46 stack |
| Speaker; microphone; automatic headphone switching (`cheip-jack`, stack) | 0.6.46 stack |
| Vibration (LDO28) | 0.6.35, 0.6.46 stack |
| Power and volume keys | 0.6.35, 0.6.46 stack |
| Wi-Fi (WPA2), Bluetooth media audio (A2DP) | 0.6.35, 0.6.46 stack |
| Backlight brightness, screen off | 0.6.46 stack |
| Automatic sleep (`s2idle`); modem wake and USB-cable wake (kernel modules, stack) | 0.6.35 (Dec 12), 0.6.46 stack |
| Rear camera: 5 MP SMIA + AF, photos/video; optional VFE 4.0 HW ISP + GPU preview/NR/HDR (stack) | 0.6.46 stack |
| Mobile data, SMS receive, GPS with XTRA (`cheip-xtra`, stack) | 0.6.46 stack |
| VoLTE calls over userspace IMS (`cheip-phone`, AMR/AMR-WB, stack) | 0.6.46 stack |

**0.6.42 official image (Dec 12, historical):** it started from the microSD
and showed the setup. The setup button was outside the screen until #180, so
nothing after the first page was tested on that image; that and the later
0.6.46 shared fixes are now in main.

Features still on the maintainer's stack only (not in official main yet):
`cheip-phone` (VoLTE), `cheip-xtra` (GPS), `cheip-jack`, the later sleep
helpers and the VFE 4.0 camera modules. Their shared parts go in separate
pull requests; this folder is updated as they land.

Not yet / limits:

- Emergency calls (`110`, `118`, `119`, `112`, `911`) are blocked and unsupported.
- Proximity sensor: it is the touchscreen's, with no Linux driver.
- Automatic brightness: the phone has no light sensor.
- Bluetooth call audio (HFP/SCO), call hold and a second call.
- VoLTE has been checked only on Rakuten Mobile (`440-11`, Japan); other carriers are untested.
- The headset microphone is not switched; a plug during a call is not followed.
- Other moneypenny models (630/635/638) are untested; the 630 is MSM8226 and needs its own tree.

## Install

Cheip OS runs from a microSD card; Windows Phone stays on the internal
memory and is one boot menu change away. Back up the phone first.

1. **Unlock the bootloader** with
   [WPInternals](https://github.com/ReneLergner/WPinternals) (Windows),
   with the FFU of your RM-1027 and a donor FFU, as for the Lumia 735 on the
   [install page](https://cheipstudio-cmyk.github.io/cheip-os/install.html).
2. **Add Cheip OS to the boot menu.** WPInternals > Switch to Mass Storage
   mode, then step 3 of the install page with **Lumia 735** selected:
   it copies the same BootShim and lk1st and adds the same boot menu entry,
   which work on the 636. The original menu is kept as
   `EFIESP\efi\Microsoft\Boot\BCD.cheipbak`.
3. **Build the 636 image** on Linux (dtc 1.7.1 or later, debugfs, sfdisk,
   python3; no root):

   ```sh
   gh release download -R cheipstudio-cmyk/cheip-os -p dist-qcom-msm8226.img.xz
   xz -d dist-qcom-msm8226.img.xz
   sh devices/microsoft-moneypenny-lte/build.sh dist-qcom-msm8226.img
   ```

4. **Write it to the microSD** (8 GB or more, erased), with a card
   reader: `dd if=dist-qcom-msm8226.img of=/dev/sdX bs=4M conv=fsync`.
   Or leave the card in the phone: lk1st shows a fastboot device for six
   seconds at every start; talk to it in that window
   (`fastboot getvar product`) and write the image with
   `fastboot stage <chunk>` + `fastboot oem sd-write <sector-hex>`, as the
   install page's step 4 does.
5. Restart (Power + Volume down). Cheip OS starts and grows to fill the card.

What has been done on a 636 (0.6.34, Dec 10 2026): the boot menu entry was
added from Linux with the install page's own code (`site/bcd.mjs`) on the
EFIESP partition in Mass Storage mode, and the image was written over
fastboot with the card in the phone. On Dec 12 the 0.6.42 image was written
with a card reader. The install page itself has not been tried with a 636.

**Automatic sleep** needs the phone's own package, built with each release
once this folder is in:
`doas apk add cheip-device-microsoft-moneypenny-lte`.

**Back to Windows Phone:** in Mass Storage mode copy `BCD.cheipbak` over
`BCD` in `EFIESP\efi\Microsoft\Boot`, or use "Start Windows Phone by
default" on the install page.

## What's here

- [`device.json`](device.json): status, what works.
- [`dtb.py`](dtb.py): the 636 device tree from the kernel's Lumia 630 DTB
  (`qcom-msm8226-microsoft-moneypenny.dtb`): model and MSM8926 compatible,
  MSM8926 modem PIL, a gpio-hog that releases the touchscreen reset
  (GPIO 16; the Windows ACPI table drives it high, nothing does under
  Linux, and without it the Synaptics controller never answers), and the
  accelerometer's mount matrix (the chip sits turned half round from the
  735's), the vibrator on LDO28 and the unused I2C bus (QUP4) removed. Then
  `scripts/dtb-lumia.py` adds SMP, GPU, Wi-Fi and audio as on the 735: the
  636 ACPI MADT has the same parking mailboxes (0x301000 + n * 0x1000).
- [`pkg/`](pkg/): the package `cheip-device-microsoft-moneypenny-lte`, with
  `cheip-sleep` (suspend-to-idle). The shell calls it after 30 s with the
  screen off; it stays awake on a cable, while sound plays, while packages
  install and while the modem is registered. Log: `/var/log/cheip-sleep.txt`;
  `touch /var/lib/cheip/no-sleep` switches it off. And `cheip-modem-setup`:
  copies the APN of the saved mobile connection to the modem and makes it
  data centric, before its radio goes on. It does nothing until the shared
  `cheip-firmware` hook calls it (that shared change is not in this pull
  request yet). Later stack helpers (`cheip-login1`, `cheip-xtra`,
  `cheip-phone`, `cheip-jack`) are not part of this pull request yet.
- [`build.sh`](build.sh): puts that tree in the boot partition of the shared
  image.

## Known issues

- On official main without the shared stack changes, mobile data setup
  (`cheip-modem-setup`), VoLTE calls, GPS XTRA, headphone switching and the
  later sleep helpers are not active yet. They are checked on the full stack;
  see the table above.
- The sound card ("Lumia 735") registers late, about 80 seconds after boot
  on 0.6.42 and two minutes after boot on 0.6.35; sounds before that are
  silent.
- Wi-Fi firmware can fail its first start in the first minute (wlan0 is
  restarted by `cheip-firmware`); if `wlan0` stays unavailable after a
  toggle, a Wi-Fi chip recovery is pending in a separate shared pull request.
- Sleep battery savings have not been measured; `cheip_wake.ko` /
  `cheip_plug.ko` and kernel patch 0019 are shared-stack pieces not in this
  pull request.
- The tree is stored as `qcom-msm8926-microsoft-superman-lte.dtb`, the name
  `extlinux.conf`, `cheip-bootfix` and `cheip-helper` expect. A kernel
  update over the air brings the stock 735 tree back and `cheip-bootfix`
  patches that one: the phone still boots, without touch. Fixed when the
  device tree name becomes per device (the shared system part of the
  second-device move).
- Edit the stock tree, never a tree already through `dtb-lumia.py`:
  decompiling it turns `cpu-release-addr` into a string and the phone boots
  on one core.
- dtc 1.7.0 writes string lists as one string with `\0` escapes, and
  compiling that back eats the "0"s of the accelerometer's mount matrix
  (the driver then fails with -EINVAL). `dtb.py` stops on dtc older than
  1.7.1.
- If something on the PC talks to the lk1st fastboot device during its six
  second window (fwupd, a fastboot command), lk1st stays in fastboot:
  `fastboot continue` boots Cheip OS.

## Hardware notes (from the Windows Phone partitions)

- Variant `DEVICE_MONEYPENNY_TDLTE_CU`, SoC package `SOC_QC8X26_16K`.
- Touch: ACPI `TSC1` (`NOKIA_TOUCH`), I2C5 address 0x4B, interrupt GPIO 17,
  reset GPIO 16; supplies S4, L6, L15. Synaptics `PLG0248-01` (S3202).
- Display: `NOKIA_PANEL`, video mode panel left running by the UEFI
  (simpledrm + Cheip's MDP pipe backend).
- Vibrator: ACPI `\_SB.VIBP`; Windows powers the motor from PMIC LDO28
  (1.81-2.0 V, 150 mA, votes in the PEP0 table), not from the PMIC's
  vibrator output.
- I2C: the 735's light and proximity sensor bus (BLSP1 QUP4) carries only
  an unused ACPI stub (`PM3P`) on the 636; reading it hangs the bus.
- Accelerometer: Kionix KX022-1020 (WHO_AM_I 0x14) at I2C0 0x1E, interrupt
  GPIO 63. Windows reads it through its sensor stack ("KX022 Square
  Kionix"); Linux drives it with kxcjk-1013 as a KX023-1025.
- Proximity: ACPI `CAP_PRX`, "Nokia capacitive proximity", a user-mode
  driver over the touchscreen. No separate chip, no light sensor, no
  magnetometer.
- Rear camera: ACPI `CAMS` (`QCOM2436`) / `CAMP` (`QCOM245E`), 5 MP SMIA
  sensor (Toshiba `0x0c-563a` rev `0302`, sensor `0x00-8658`) on CCI bus 0
  address `0x10`, with built-in VCM autofocus (`ACTUATOR_CAPABILITY` 0x04,
  `focus_change` at reg `0x0d80`). Supplies: `vana` L19 (2.85 V), `vcore`
  and CSI `vdda` L4 (1.2 V), `vio` LVS1 (1.8 V); MCLK0 on GPIO 26 (19.2 MHz);
  2 data lanes on CSIPHY0 (clock lane 1, data lanes 0 and 2). No front camera
  or flash LED. SoC ISP is VFE 4.0 (`VFE_0_HW_VERSION` `0x20010014`).
