'use strict';
// Public fallback only. Never store account payloads in Cache Storage.
const version = 'console-offline-v1';
const pages = new Set(['/', '/welcome', '/overview', '/pm', '/usage', '/requests',
  '/devices', '/backups', '/settings', '/setup', '/pair', '/models',
  '/ticket', '/keys', '/account', '/notices', '/admin', '/telemetry', '/telemetry-privacy']);
self.addEventListener('install',event => {
  event.waitUntil(caches.open(version).then(cache => cache.add('/offline.html')));
});
self.addEventListener('activate',event => {
  event.waitUntil(caches.keys().then(keys => Promise.all(keys
    .filter(key => key.startsWith('console-offline-') && key !== version)
    .map(key => caches.delete(key)))).then(() => self.clients.claim()));
});
self.addEventListener('fetch',event => {
  const url = new URL(event.request.url);
  if (event.request.mode !== 'navigate' || url.origin !== self.location.origin || !pages.has(url.pathname)) return;
  event.respondWith(fetch(event.request).catch(async () => {
    const cache = await caches.open(version);
    return (await cache.match('/offline.html')) ?? Response.error();
  }));
});
