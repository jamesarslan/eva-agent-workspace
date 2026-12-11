// eva-d dashboard service worker (served at /sw.js, scope /).
//
// It exists only so the dashboard can show notifications through a service worker registration
// (required on Android Chrome, more reliable on phones) and handle clicks on them. It has NO
// fetch handler: it never intercepts, caches or rewrites a request, so the dashboard and every
// /api/* call always go straight to the network and a stale page can never be served.
//
// Web Push (notifications while every tab is closed) would plug in here as a 'push' listener that
// calls self.registration.showNotification(). It also needs VAPID keys, a subscription endpoint
// and a push sender in eva-d, so it is deliberately not implemented.
//
// Bump SW_VERSION whenever this file changes.
const SW_VERSION = 'eva-sw-2';

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', event => event.waitUntil(self.clients.claim()));

// Only same-page hash routes such as #/inbox/c/<id> are accepted as click targets.
const safeHash = h => (typeof h === 'string' && /^#\/[A-Za-z0-9\-._~%/]*$/.test(h) ? h : '#/inbox');

self.addEventListener('notificationclick', event => {
  event.notification.close();
  const hash = safeHash(event.notification.data && event.notification.data.hash);
  const work = (async () => {
    const scope = new URL('app/', self.registration.scope);
    const wins = (await self.clients.matchAll({ type: 'window', includeUncontrolled: true }))
      .filter(c => { const u = new URL(c.url); return u.origin === scope.origin && u.pathname === scope.pathname; });
    const win = wins.find(c => c.focused) || wins.find(c => c.visibilityState === 'visible') || wins[0];
    if (win) {
      try { await win.focus(); } catch (_) { /* focus needs a real click; the route still changes */ }
      win.postMessage({ type: 'eva-open', hash });
      return;
    }
    await self.clients.openWindow(scope.href + hash);
  })();
  try { event.waitUntil(work); } catch (_) { /* synthetic events in tests */ }
});

self.addEventListener('message', event => {
  if (event.data && event.data.type === 'eva-sw-version' && event.source) event.source.postMessage({ type: 'eva-sw-version', version: SW_VERSION });
});
