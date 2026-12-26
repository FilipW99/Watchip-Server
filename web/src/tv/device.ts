// The little the TV apps need from the TV itself: which TV it is, its
// address on the home network (to look for servers there), remote keys,
// and leaving the app. LG webOS and Samsung Tizen do each differently.

interface PalmServiceBridge {
  onservicecallback: (message: string) => void;
  call: (uri: string, params: string) => void;
}

interface TizenNetwork {
  ipAddress?: string;
}

declare global {
  interface Window {
    PalmSystem?: { platformBack?: () => void };
    PalmServiceBridge?: new () => PalmServiceBridge;
    tizen?: {
      application: { getCurrentApplication: () => { exit: () => void } };
      tvinputdevice?: { registerKey: (name: string) => void };
      systeminfo?: {
        getPropertyValue: (
          property: string,
          success: (value: TizenNetwork) => void,
          error?: (err: unknown) => void,
        ) => void;
      };
    };
    webapis?: { network?: { getIp?: () => string } };
  }
}

export type Platform = 'webos' | 'tizen';

/** Which TV app this is: the build sets it, the user agent confirms it. */
export function platform(): Platform {
  if (window.tizen || /Tizen/i.test(navigator.userAgent)) return 'tizen';
  return 'webos';
}

/** Leaves the app, back to the TV's home screen or the previous app. */
export function exitApp() {
  try {
    if (window.tizen) {
      window.tizen.application.getCurrentApplication().exit();
      return;
    }
    if (window.PalmSystem && window.PalmSystem.platformBack) {
      // On webOS 6 and later this asks "Exit the app?" itself.
      window.PalmSystem.platformBack();
      return;
    }
  } catch {
    // Fall through to closing the window.
  }
  window.close();
}

/** Remote keys Samsung TVs only deliver to apps that ask for them. */
export function registerKeys() {
  const input = window.tizen && window.tizen.tvinputdevice;
  if (!input) return;
  const keys = [
    'MediaPlayPause',
    'MediaPlay',
    'MediaPause',
    'MediaStop',
    'MediaFastForward',
    'MediaRewind',
    'MediaTrackPrevious',
    'MediaTrackNext',
    'Caption',
  ];
  for (const key of keys) {
    try {
      input.registerKey(key);
    } catch {
      // Not on this model's remote.
    }
  }
}

/** The TV's IPv4 address on the home network, when the TV says. */
export function localAddress(): Promise<string | null> {
  return new Promise((resolve) => {
    let settled = false;
    const done = (ip: string | null | undefined) => {
      if (settled) return;
      settled = true;
      resolve(ip && /^\d+\.\d+\.\d+\.\d+$/.test(ip) && ip !== '0.0.0.0' ? ip : null);
    };
    window.setTimeout(() => done(null), 3000);
    try {
      if (window.PalmServiceBridge) {
        const bridge = new window.PalmServiceBridge();
        bridge.onservicecallback = (message: string) => {
          try {
            const status = JSON.parse(message) as {
              wired?: { state?: string; ipAddress?: string };
              wifi?: { state?: string; ipAddress?: string };
            };
            const wired = status.wired && status.wired.state === 'connected' ? status.wired.ipAddress : null;
            const wifi = status.wifi && status.wifi.state === 'connected' ? status.wifi.ipAddress : null;
            done(wired || wifi);
          } catch {
            done(null);
          }
        };
        bridge.call('luna://com.palm.connectionmanager/getStatus', '{}');
        return;
      }
      if (window.webapis && window.webapis.network && window.webapis.network.getIp) {
        done(window.webapis.network.getIp());
        return;
      }
      const systeminfo = window.tizen && window.tizen.systeminfo;
      if (systeminfo) {
        systeminfo.getPropertyValue(
          'ETHERNET_NETWORK',
          (wired) => {
            if (wired && wired.ipAddress) done(wired.ipAddress);
            else systeminfo.getPropertyValue('WIFI_NETWORK', (wifi) => done(wifi && wifi.ipAddress), () => done(null));
          },
          () => systeminfo.getPropertyValue('WIFI_NETWORK', (wifi) => done(wifi && wifi.ipAddress), () => done(null)),
        );
        return;
      }
    } catch {
      // Fall through.
    }
    // In a browser (development), ?ip= stands in for the TV's address.
    done(new URLSearchParams(window.location.search).get('ip'));
  });
}
