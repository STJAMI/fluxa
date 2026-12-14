/**
 * Fluxa Chromium Manifest V3 Background Service Worker Entrypoint
 * Compatible with Google Chrome, Microsoft Edge, Brave, Opera, Opera GX, Vivaldi,
 * Chromium, Arc, and Supermium (Chromium 109+ on Windows 7 SP1 through Windows 11).
 * Classic worker script with zero ES module import/export syntax.
 */
'use strict';

importScripts('auto-capture.js', 'media-sniffer.js', 'index.js');
