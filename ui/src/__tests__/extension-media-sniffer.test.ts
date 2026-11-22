// @ts-nocheck
import { describe, it, expect } from 'vitest';

// Import media sniffer from extension/firefox/background/media-sniffer.js
import {
  isMediaRequest,
  classifyMediaType,
  TabMediaRegistry,
  resolveMediaTargetForVideo,
  handleTabUpdated,
  isYtdlpSupportedPage,
} from '../../../extension/firefox/background/media-sniffer.js';
// @ts-ignore
import { handleVideoButtonClick } from '../../../extension/firefox/content/video-button.js';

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

  it('deduplicates adaptive streaming range-chunk URLs (e.g. YouTube videoplayback)', () => {
    const registry = new TabMediaRegistry();
    const tabId = 101;

    // First chunk from YouTube videoplayback
    const chunk1 = registry.addMedia(tabId, {
      url: 'https://rr1---sn-abc.googlevideo.com/videoplayback?id=xyz123&itag=137&range=0-1048575&rn=1&rbuf=5000',
      title: 'YouTube Stream',
      contentType: 'video/mp4',
    });
    expect(chunk1).toBe(true);

    // Second chunk from the same stream (only range/rn/rbuf differs) -> MUST BE DEDUPLICATED
    const chunk2 = registry.addMedia(tabId, {
      url: 'https://rr1---sn-abc.googlevideo.com/videoplayback?id=xyz123&itag=137&range=1048576-2097151&rn=2&rbuf=10000',
      title: 'YouTube Stream',
      contentType: 'video/mp4',
    });
    expect(chunk2).toBe(false);

    // Third chunk with different itag (e.g. audio stream vs video stream) -> Can be added
    const chunk3 = registry.addMedia(tabId, {
      url: 'https://rr1---sn-abc.googlevideo.com/videoplayback?id=xyz123&itag=140&range=0-524288&rn=1&rbuf=2000',
      title: 'YouTube Audio Stream',
      contentType: 'audio/mp4',
    });
    expect(chunk3).toBe(true);

    // Generic range stream chunks
    const genericChunk1 = registry.addMedia(tabId, {
      url: 'https://cdn.example.com/media/stream.mp4?range=0-50000&chunk=1',
      title: 'Generic Stream',
      contentType: 'video/mp4',
    });
    expect(genericChunk1).toBe(true);

    const genericChunk2 = registry.addMedia(tabId, {
      url: 'https://cdn.example.com/media/stream.mp4?range=50001-100000&chunk=2',
      title: 'Generic Stream',
      contentType: 'video/mp4',
    });
    expect(genericChunk2).toBe(false);

    const mediaList = registry.getTabMedia(tabId);
    expect(mediaList.length).toBe(3); // chunk1, chunk3, genericChunk1
  });

  it('resolves stream for blob video elements and never sends blob: URLs to host', () => {
    // 1. Direct video source (e.g. <video src="https://example.com/movie.mp4">)
    const directTarget = resolveMediaTargetForVideo(
      { src: 'https://example.com/movie.mp4' },
      [],
      'https://example.com/page'
    );
    expect(directTarget.url).toBe('https://example.com/movie.mp4');
    expect(directTarget.mediaType).toBe('direct');

    // 2. Video element with blob: src and sniffed HLS stream
    const sniffedStreams = [
      {
        url: 'https://cdn.example.com/stream.m3u8',
        mediaType: 'hls',
        contentType: 'application/vnd.apple.mpegurl',
      },
    ];
    const blobWithSniffed = resolveMediaTargetForVideo(
      { src: 'blob:https://example.com/uuid-1234' },
      sniffedStreams,
      'https://example.com/watch?v=123'
    );
    expect(blobWithSniffed.url).toBe('https://cdn.example.com/stream.m3u8');
    expect(blobWithSniffed.mediaType).toBe('hls');
    expect(blobWithSniffed.url.startsWith('blob:')).toBe(false);

    // 3. Video element with blob: src and NO sniffed stream -> NEVER returns HTML watch page
    const blobWithoutSniffed = resolveMediaTargetForVideo(
      { src: 'blob:https://example.com/uuid-5678' },
      [],
      'https://example.com/watch?v=123'
    );
    expect(blobWithoutSniffed.url).not.toBe('https://example.com/watch?v=123');
    expect(blobWithoutSniffed.url).toBe('');
    expect(blobWithoutSniffed.error).toBe('no_stream_detected');
  });

  it('detects YouTube videoplayback stream with octet-stream Content-Type and strips range for download', () => {
    const ytUrlWithRange = 'https://rr1---sn-abc.googlevideo.com/videoplayback?expire=123&ei=456&ip=1.2.3.4&id=xyz999&itag=18&mime=video%2Fmp4&range=0-1048575&rn=1&rbuf=5000';
    // 1. isMediaRequest identifies stream via mime query parameter even when contentType is application/octet-stream
    expect(isMediaRequest(ytUrlWithRange, 'application/octet-stream')).toBe(true);

    // 2. TabMediaRegistry adds stream and strips range/rn/rbuf so Fluxa downloads the full stream
    const registry = new TabMediaRegistry();
    const tabId = 202;
    const added = registry.addMedia(tabId, {
      url: ytUrlWithRange,
      contentType: 'application/octet-stream',
    });
    expect(added).toBe(true);

    const mediaList = registry.getTabMedia(tabId);
    expect(mediaList.length).toBe(1);
    expect(mediaList[0].url).not.toContain('range=');
    expect(mediaList[0].url).not.toContain('rn=');
    expect(mediaList[0].url).not.toContain('rbuf=');
    expect(mediaList[0].url).toContain('id=xyz999');
    expect(mediaList[0].url).toContain('itag=18');
  });

  it('clicking video button triggers immediate sending feedback and updates pill on success or failure', () => {
    const states: string[] = [];
    let sentMessage: any = null;

    const mockVideo = {
      currentSrc: 'blob:https://example.com/player-blob-99',
    };

    // 1. Success case
    handleVideoButtonClick(mockVideo, {
      sendMessage: (msg: any, cb: (res: any) => void) => {
        sentMessage = msg;
        // Background resolves media and forwards to host
        const resolved = resolveMediaTargetForVideo(
          { src: msg.videoSrc },
          [{ url: 'https://cdn.example.com/master.m3u8', mediaType: 'hls' }],
          msg.pageUrl
        );
        expect(resolved.url.startsWith('blob:')).toBe(false);
        expect(resolved.url).toBe('https://cdn.example.com/master.m3u8');
        cb({ ok: true, download_id: 'dl-test-uuid' });
      },
      setButtonState: (state: string) => {
        states.push(state);
      },
      documentTitle: 'Test Video Stream',
      pageHref: 'https://example.com/watch?v=99',
    });

    expect(states).toEqual(['sending', 'sent']);
    expect(sentMessage.type).toBe('CAPTURE_VIDEO_ELEMENT');
    expect(sentMessage.videoSrc).toBe('blob:https://example.com/player-blob-99');

    // 2. Offline / host error case
    states.length = 0;
    handleVideoButtonClick(mockVideo, {
      sendMessage: (_msg: any, cb: (res: any) => void) => {
        cb({ ok: false, error: 'fluxa_not_running' });
      },
      setButtonState: (state: string) => {
        states.push(state);
      },
      documentTitle: 'Test Video Stream',
      pageHref: 'https://example.com/watch?v=99',
    });

    expect(states).toEqual(['sending', 'offline']);

    // 3. No stream detected (e.g. YouTube blob video before video starts playing)
    const errorDetails: string[] = [];
    states.length = 0;
    handleVideoButtonClick(mockVideo, {
      sendMessage: (_msg: any, cb: (res: any) => void) => {
        cb({ ok: false, error: 'no_stream_detected' });
      },
      setButtonState: (state: string, detail?: string) => {
        states.push(state);
        if (detail) errorDetails.push(detail);
      },
      documentTitle: 'YouTube Video',
      pageHref: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ',
    });

    expect(states).toEqual(['sending', 'error']);
    expect(errorDetails).toEqual(['no_stream_detected']);
  });

  it('detects googlevideo.com/videoplayback without mime or Content-Type, and tabs.onUpdated status loading does not wipe tab media', () => {
    // 1. googlevideo.com/videoplayback with itag query param (even without mime or Content-Type) is detected
    const ytUrlWithoutMime = 'https://rr1---sn-abc.googlevideo.com/videoplayback?expire=123&ei=456&ip=1.2.3.4&id=xyz123&itag=18&source=youtube';
    expect(isMediaRequest(ytUrlWithoutMime, undefined)).toBe(true);
    expect(isMediaRequest(ytUrlWithoutMime, 'application/octet-stream')).toBe(true);

    // 2. tabs.onUpdated with status: 'loading' without a top-level URL change does NOT wipe tab media
    const registry = new TabMediaRegistry();
    const tabUrls = new Map();
    const tabId = 42;

    tabUrls.set(tabId, 'https://www.youtube.com/watch?v=xyz123');

    // Sniff media stream into tab
    const added = registry.addMedia(tabId, {
      url: ytUrlWithoutMime,
      contentType: 'application/octet-stream',
    });
    expect(added).toBe(true);
    expect(registry.getTabMedia(tabId).length).toBe(1);

    // Fire status: 'loading' (e.g. subframe/SPA fetch during playback) -> MUST NOT WIPE MEDIA
    const clearedOnLoading = handleTabUpdated(registry, tabUrls, tabId, {
      status: 'loading',
    });
    expect(clearedOnLoading).toBe(false);
    expect(registry.getTabMedia(tabId).length).toBe(1);

    // Fire status: 'complete' without URL change -> MUST NOT WIPE MEDIA
    const clearedOnComplete = handleTabUpdated(registry, tabUrls, tabId, {
      status: 'complete',
    });
    expect(clearedOnComplete).toBe(false);
    expect(registry.getTabMedia(tabId).length).toBe(1);

    // Fire status: 'loading' with same URL (e.g. anchor / hash change or duplicate) -> MUST NOT WIPE MEDIA
    const clearedOnHash = handleTabUpdated(registry, tabUrls, tabId, {
      url: 'https://www.youtube.com/watch?v=xyz123#t=30s',
      status: 'loading',
    });
    expect(clearedOnHash).toBe(false);
    expect(registry.getTabMedia(tabId).length).toBe(1);

    // Fire URL change to a DIFFERENT page URL -> MUST CLEAR MEDIA
    const clearedOnNavigation = handleTabUpdated(registry, tabUrls, tabId, {
      url: 'https://www.youtube.com/watch?v=otherVideo999',
    });
    expect(clearedOnNavigation).toBe(true);
    expect(registry.getTabMedia(tabId).length).toBe(0);
  });

  it('sanitizes YouTube video title to <= 120 chars without control chars, newlines, or double dots', () => {
    const rawTitle = 'Epic Video: Rick Astley..\r\nNever Gonna Give You Up! \x07\x1b Featuring: An Extremely Long Title That Exceeds The Maximum Allowed Windows Path Character Budget And Needs Proper Trimming...';
    const sanitized = (FluxaMediaSniffer as any).sanitizeCapturedFilename(rawTitle, '.mp4');
    expect(sanitized).toBeDefined();
    expect(sanitized.length).toBeLessThanOrEqual(120);
    expect(sanitized.endsWith('.mp4')).toBe(true);
    expect(sanitized).not.toMatch(/[\r\n\x00-\x1f\x7f]/);
    expect(sanitized).not.toContain('..');
    expect(sanitized).not.toMatch(/[\\/:*?"<>|]/);
  });

  it('identifies yt-dlp supported video pages (YouTube, Vimeo, Twitch, etc.) and routes floating button directly to yt-dlp quality picker without requiring playback', () => {
    // 1. isYtdlpSupportedPage checks
    expect(typeof isYtdlpSupportedPage).toBe('function');
    expect(isYtdlpSupportedPage('https://www.youtube.com/watch?v=aqz-KE-bpKQ')).toBe(true);
    expect(isYtdlpSupportedPage('https://youtu.be/aqz-KE-bpKQ')).toBe(true);
    expect(isYtdlpSupportedPage('https://vimeo.com/76979871')).toBe(true);
    expect(isYtdlpSupportedPage('https://www.twitch.tv/videos/123456789')).toBe(true);
    expect(isYtdlpSupportedPage('https://twitter.com/user/status/123456789')).toBe(true);
    expect(isYtdlpSupportedPage('https://x.com/user/status/123456789')).toBe(true);
    expect(isYtdlpSupportedPage('https://example.com/normal-page')).toBe(false);

    // 2. On YouTube with blob src and NO streams sniffed yet, resolveMediaTargetForVideo resolves page URL with mediaType 'ytdlp'
    const ytTarget = resolveMediaTargetForVideo(
      { src: 'blob:https://www.youtube.com/uuid-999' },
      [],
      'https://www.youtube.com/watch?v=aqz-KE-bpKQ'
    );
    expect(ytTarget.url).toBe('https://www.youtube.com/watch?v=aqz-KE-bpKQ');
    expect(ytTarget.mediaType).toBe('ytdlp');
    expect(ytTarget.source).toBe('ytdlp_page');
    expect(ytTarget.error).toBeUndefined();

    // 3. Normal website without yt-dlp support and no sniffed streams still returns no_stream_detected
    const normalTarget = resolveMediaTargetForVideo(
      { src: 'blob:https://generic-news.com/blob-111' },
      [],
      'https://generic-news.com/article'
    );
    expect(normalTarget.error).toBe('no_stream_detected');
  });
});
