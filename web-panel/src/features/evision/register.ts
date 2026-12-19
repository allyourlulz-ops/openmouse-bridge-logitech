/**
 * Registers the EVision K708 with the panel's device discovery.
 *
 * Logitech build of OpenMouse Bridge. Called once from main.tsx. Adds the
 * K708's lighting collection (cable and dongle) to the shared HID filter list,
 * so the browser picker offers it and Bridge is asked for its vendor id. Bridge
 * itself has no vendor allow-list: it lists the vendor ids the panel asks for.
 */
import { HID_FILTERS } from "../../device/hid-filters.ts";
import { EVISION_USAGE_PAGE, EVISION_VENDOR_ID, K708_PRODUCT_IDS } from "./k708-protocol.ts";

export const K708_HID_FILTERS: readonly HIDDeviceFilter[] = K708_PRODUCT_IDS.map((productId) => ({
  vendorId: EVISION_VENDOR_ID, productId, usagePage: EVISION_USAGE_PAGE,
}));

export function registerEvisionK708(filters: HIDDeviceFilter[] = HID_FILTERS): void {
  for (const filter of K708_HID_FILTERS) {
    const present = filters.some((entry) => entry.vendorId === filter.vendorId && entry.productId === filter.productId
      && entry.usagePage === filter.usagePage);
    if (!present) filters.push(filter);
  }
}
