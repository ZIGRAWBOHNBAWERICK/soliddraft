// WebCodecs, as web.rs uses it: an encoder and what it has given so far.

export function supported() {
  return typeof VideoEncoder === 'function' && typeof VideoFrame === 'function';
}

const BT709 = { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false };

class Session {
  constructor(width, height, fps, bitrate, codec) {
    this.size = [width, height];
    this.fps = fps;
    this.pictures = [];
    this.keys = [];
    this.description = null;
    this.error = null;
    this.flushed = false;
    this.ending = false;
    this.encoder = new VideoEncoder({
      output: (chunk, metadata) => {
        const description = metadata?.decoderConfig?.description;
        if (description) {
          this.description = ArrayBuffer.isView(description)
            ? new Uint8Array(description.buffer, description.byteOffset, description.byteLength).slice()
            : new Uint8Array(description).slice();
        }
        const data = new Uint8Array(chunk.byteLength);
        chunk.copyTo(data);
        this.pictures.push(data);
        this.keys.push(chunk.type === 'key');
      },
      error: (error) => {
        this.error = error;
      },
    });
    this.encoder.configure({
      codec,
      width,
      height,
      bitrate,
      framerate: fps,
      latencyMode: 'quality',
      // Drawn pictures with sharp edges, not camera video.
      contentHint: 'detail',
      avc: { format: 'avc' },
    });
  }

  fail() {
    if (this.error) throw this.error;
  }

  push(y, u, v, number) {
    this.fail();
    const [width, height] = this.size;
    const data = new Uint8Array(y.length + u.length + v.length);
    data.set(y, 0);
    data.set(u, y.length);
    data.set(v, y.length + u.length);
    const frame = new VideoFrame(data, {
      format: 'I420',
      codedWidth: width,
      codedHeight: height,
      timestamp: Math.round((number * 1e6) / this.fps),
      duration: Math.round(1e6 / this.fps),
      colorSpace: BT709,
    });
    try {
      this.encoder.encode(frame, { keyFrame: number % (2 * this.fps) === 0 });
    } finally {
      frame.close();
    }
  }

  queued() {
    return this.encoder.encodeQueueSize;
  }

  end() {
    this.fail();
    if (!this.ending) {
      this.ending = true;
      this.encoder.flush().then(
        () => {
          this.flushed = true;
        },
        (error) => {
          this.error = error;
        },
      );
    }
    if (!this.flushed) return undefined;
    if (!this.description) throw new Error('it did not describe the video');
    return [this.description, this.pictures, this.keys];
  }

  close() {
    if (this.encoder.state !== 'closed') this.encoder.close();
  }
}

export function open(width, height, fps, bitrate, codec) {
  return new Session(width, height, fps, bitrate, codec);
}
