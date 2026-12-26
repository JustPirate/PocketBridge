import http from 'node:http';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const WEBSITE_ROOT = path.resolve(__dirname, '..');

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.woff2': 'font/woff2',
  '.svg': 'image/svg+xml',
  '.json': 'application/json; charset=utf-8',
  '.png': 'image/png',
};

function parseCliArgs(argv) {
  let host = process.env.HOST || '127.0.0.1';
  let port = process.env.PORT !== undefined ? Number(process.env.PORT) : 4173;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--host' && i + 1 < argv.length) {
      host = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--host=')) {
      host = arg.slice('--host='.length);
    } else if (arg === '--port' && i + 1 < argv.length) {
      port = Number(argv[i + 1]);
      i += 1;
    } else if (arg.startsWith('--port=')) {
      port = Number(arg.slice('--port='.length));
    }
  }

  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    throw new Error(`Invalid port: ${port}`);
  }

  return { host, port };
}

function sendPlain(res, statusCode, message, method) {
  const body = `${message}\n`;
  res.writeHead(statusCode, {
    'Content-Type': 'text/plain; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'X-Content-Type-Options': 'nosniff',
  });
  if (method === 'HEAD') {
    res.end();
  } else {
    res.end(body);
  }
}

function resolveRequestPath(rawUrl) {
  const withoutHash = (rawUrl || '/').split('#')[0];
  const rawPathname = withoutHash.split('?')[0] || '/';

  let decodedPathname;
  try {
    decodedPathname = decodeURIComponent(rawPathname);
  } catch {
    return { status: 400, filePath: null };
  }

  if (decodedPathname.includes('\0')) {
    return { status: 403, filePath: null };
  }

  const normalizedSlashes = decodedPathname.replace(/\\/g, '/');
  const rawSegments = normalizedSlashes.split('/');
  if (rawSegments.some((segment) => segment === '..')) {
    return { status: 403, filePath: null };
  }

  const relativePath =
    normalizedSlashes === '/' ? 'index.html' : normalizedSlashes.replace(/^\/+/, '');
  const resolved = path.resolve(WEBSITE_ROOT, relativePath);

  if (resolved !== WEBSITE_ROOT && !resolved.startsWith(`${WEBSITE_ROOT}${path.sep}`)) {
    return { status: 403, filePath: null };
  }

  return { status: 200, filePath: resolved };
}

export function createStaticServer() {
  return http.createServer(async (req, res) => {
    const method = (req.method || 'GET').toUpperCase();
    if (method !== 'GET' && method !== 'HEAD') {
      sendPlain(res, 405, 'Method Not Allowed', method);
      return;
    }

    const { status, filePath } = resolveRequestPath(req.url);
    if (status !== 200 || !filePath) {
      sendPlain(res, status, status === 403 ? 'Forbidden' : 'Bad Request', method);
      return;
    }

    let targetPath = filePath;
    try {
      let stat = await fs.stat(targetPath);
      if (stat.isDirectory()) {
        targetPath = path.join(targetPath, 'index.html');
        stat = await fs.stat(targetPath);
      }

      if (!stat.isFile()) {
        sendPlain(res, 404, 'Not Found', method);
        return;
      }

      const ext = path.extname(targetPath).toLowerCase();
      const contentType = MIME_TYPES[ext] || 'application/octet-stream';
      const data = method === 'HEAD' ? null : await fs.readFile(targetPath);

      res.writeHead(200, {
        'Content-Type': contentType,
        'Content-Length': stat.size,
        'Cache-Control': 'no-cache',
        'X-Content-Type-Options': 'nosniff',
      });

      if (method === 'HEAD') {
        res.end();
      } else {
        res.end(data);
      }
    } catch (err) {
      if (err && (err.code === 'ENOENT' || err.code === 'ENOTDIR')) {
        sendPlain(res, 404, 'Not Found', method);
      } else if (err && err.code === 'EACCES') {
        sendPlain(res, 403, 'Forbidden', method);
      } else {
        sendPlain(res, 500, 'Internal Server Error', method);
      }
    }
  });
}

export async function startStaticServer(options = {}) {
  const host = options.host ?? '127.0.0.1';
  const port = options.port ?? 4173;
  const server = createStaticServer();

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, host, () => {
      server.removeListener('error', reject);
      resolve();
    });
  });

  const addr = server.address();
  const boundPort = typeof addr === 'object' && addr ? addr.port : port;
  const urlHost = host.includes(':') ? `[${host}]` : host;
  const url = `http://${urlHost}:${boundPort}/`;

  return { server, host, port: boundPort, url };
}

const isEntry =
  process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;

if (isEntry) {
  const { host, port } = parseCliArgs(process.argv.slice(2));
  const { server, url } = await startStaticServer({ host, port });
  process.stdout.write(`${url}\n`);

  const shutdown = () => {
    server.close(() => {
      process.exit(0);
    });
  };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
}
