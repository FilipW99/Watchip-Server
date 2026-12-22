// What the client runs on, for the few places that differ on a TV.

import { tvApp } from './shell';

const ua = typeof navigator !== 'undefined' ? navigator.userAgent : '';

/** A TV browser: LG webOS or Samsung Tizen (and other smart TVs). */
export function isTv(): boolean {
  return !!tvApp || /Web0S|webOS|Tizen|SMART-TV|SmartTV|HbbTV|NetCast/i.test(ua);
}

/** How this device is named in the server's list of signed-in devices. */
export function deviceName(): string {
  if (tvApp === 'webos' || /Web0S|webOS/i.test(ua)) return 'LG TV';
  if (tvApp === 'tizen' || /Tizen/i.test(ua)) return 'Samsung TV';
  if (isTv()) return 'TV';
  if (/Android/i.test(ua)) return 'Android';
  if (/iPhone|iPad/i.test(ua)) return 'iOS';
  if (/Macintosh/i.test(ua)) return 'Mac browser';
  if (/Windows/i.test(ua)) return 'Windows browser';
  return 'Web browser';
}
