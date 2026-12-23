// The licence state the whole app shares: loaded at start, renewed in the
// background, and updated when the person activates or releases a key.
import { activateLicence, licenceStatus, releaseLicence, renewLicence } from './api.js';

export const licence = $state({ status: null, dialog: false });

/** Whether the paid tests are unlocked on this computer. */
export function isPro() {
  return licence.status?.plan === 'pro' || licence.status?.plan === 'shop';
}

export async function loadLicence() {
  try {
    licence.status = await licenceStatus();
    licence.status = (await renewLicence()) ?? licence.status;
  } catch {
    // No licence information: everything paid stays locked.
  }
}

export async function activate(key) {
  licence.status = await activateLicence(key);
  return licence.status;
}

export async function release() {
  licence.status = await releaseLicence();
  return licence.status;
}

export function openProDialog() {
  licence.dialog = true;
}
