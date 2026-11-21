// @ts-nocheck
import { describe, it, expect } from 'vitest';

// Import media sniffer from extension/firefox/background/media-sniffer.js
import {
  isMediaRequest,
  classifyMediaType,
  TabMediaRegistry,
} from '../../../extension/firefox/background/media-sniffer.js';

describe('Media Sniffer & Stream Detection Unit Tests', () => {
  it('identifies streaming media and direct video by URL or Content-Type', () => {
    // 1. Direct video by extension
    expect(isMediaRequest('https://example.com/video.mp4', undefined)).toBe(true);
    expect(isMediaRequest('https://example.com/stream.webm?token=123', undefined)).toBe(true);
    expect(isMediaRequest('https://example.com/clip.mkv', undefined)).toBe(true);

    // 2. HLS stream manifests
    expect(isMediaRequest('https://example.com/master.m3u8', undefined)).toBe(true);
    expect(isMediaRequest('https://example.com/live/index.m3u8?s=xyz', undefined)).toBe(true);
    expect(isMediaRequest('https://example.com/stream', 'application/vnd.apple.mpegurl')).toBe(true);
    expect(isMediaRequest('https://example.com/playlist', 'application/x-mpegurl')).toBe(true);

    // 3. DASH stream manifests
    expect(isMediaRequest('https://example.com/manifest.mpd', undefined)).toBe(true);
    expect(isMediaRequest('https://example.com/dash-feed', 'application/dash+xml')).toBe(true);

    // 4. MIME type video/*
    expect(isMediaRequest('https://example.com/api/get_media', 'video/mp4')).toBe(true);
    expect(isMediaRequest('https://example.com/api/stream', 'video/webm')).toBe(true);

    // 5. Non-media requests should be rejected
    expect(isMediaRequest('https://example.com/index.html', 'text/html')).toBe(false);
    expect(isMediaRequest('https://example.com/style.css', 'text/css')).toBe(false);
    expect(isMediaRequest('https://example.com/script.js', 'application/javascript')).toBe(false);
    expect(isMediaRequest('https://example.com/image.png', 'image/png')).toBe(false);
  });

  it('classifies media types correctly into direct, hls, and dash', () => {
    expect(classifyMediaType('https://example.com/stream.m3u8', undefined)).toBe('hls');
    expect(classifyMediaType('https://example.com/stream', 'application/vnd.apple.mpegurl')).toBe('hls');
    expect(classifyMediaType('https://example.com/manifest.mpd', undefined)).toBe('dash');
    expect(classifyMediaType('https://example.com/dash', 'application/dash+xml')).toBe('dash');
    expect(classifyMediaType('https://example.com/movie.mp4', 'video/mp4')).toBe('direct');
  });

  it('deduplicates items in TabMediaRegistry and suppresses raw chunks when parent stream exists', () => {
    const registry = new TabMediaRegistry();
    const tabId = 42;

    // 1. Add HLS master stream
    const addedHls = registry.addMedia(tabId, {
      url: 'https://stream.example.com/video/master.m3u8',
      title: 'Sample Stream',
      contentType: 'application/vnd.apple.mpegurl',
    });
    expect(addedHls).toBe(true);

    // 2. Duplicate HLS stream is rejected
    const dupHls = registry.addMedia(tabId, {
      url: 'https://stream.example.com/video/master.m3u8',
      title: 'Sample Stream Duplicate',
      contentType: 'application/vnd.apple.mpegurl',
    });
    expect(dupHls).toBe(false);

    // 3. Raw .ts segment chunk for an active HLS stream should be suppressed
    const chunkTs = registry.addMedia(tabId, {
      url: 'https://stream.example.com/video/segment_0001.ts',
      title: 'Raw segment',
      contentType: 'video/mp2t',
    });
    expect(chunkTs).toBe(false);

    // 4. Raw .m4s chunk should also be suppressed when stream manifest is present
    const chunkM4s = registry.addMedia(tabId, {
      url: 'https://stream.example.com/video/chunk_1.m4s',
      title: 'Raw dash chunk',
      contentType: 'video/iso.segment',
    });
    expect(chunkM4s).toBe(false);

    // Verify registry only contains the 1 master stream
    const tabMedia = registry.getTabMedia(tabId);
    expect(tabMedia.length).toBe(1);
    expect(tabMedia[0].mediaType).toBe('hls');
    expect(tabMedia[0].url).toBe('https://stream.example.com/video/master.m3u8');

    // 5. Clearing tab removes media
    registry.clearTab(tabId);
    expect(registry.getTabMedia(tabId).length).toBe(0);
  });
});
