<?php

declare(strict_types=1);

use Intervention\Image\Drivers\Gd\Driver as GdDriver;
use Intervention\Image\ImageManager;
use League\Glide\Filesystem\FileNotFoundException;
use League\Glide\Manipulators\Helpers\Color;
use League\Glide\Manipulators\Helpers\Dimension;
use League\Glide\Responses\PsrResponseFactory;
use League\Glide\Server;
use League\Glide\ServerFactory;
use League\Glide\Signatures\SignatureException;
use League\Glide\Signatures\SignatureFactory;
use League\Glide\Urls\UrlBuilderFactory;
use Nyholm\Psr7\Response;
use Nyholm\Psr7\Stream;

require __DIR__ . '/vendor/autoload.php';

$casesDir = dirname(__DIR__) . '/cases';
$outDir = dirname(__DIR__) . '/fixtures';
@mkdir($outDir, 0o755, true);

/** @var array<string, string> $sources */
$sources = generateSyntheticSources($outDir);

$installed = json_decode((string) file_get_contents(__DIR__ . '/vendor/composer/installed.json'), true, flags: JSON_THROW_ON_ERROR);
$versions = [];
foreach ($installed['packages'] ?? $installed as $package) {
    $versions[$package['name']] = $package['version'];
}
ksort($versions);

$files = glob($casesDir . '/*.json') ?: [];
sort($files);

foreach ($files as $file) {
    $group = basename($file, '.json');
    $cases = json_decode((string) file_get_contents($file), true, flags: JSON_THROW_ON_ERROR);
    $out = [];
    foreach ($cases['cases'] as $case) {
        $out[] = ['id' => $case['id'], 'out' => dispatch($case, $sources)];
    }
    $fixture = [
        'generated_by' => [
            'generator' => 'conformance/php/generate.php',
            'php' => PHP_VERSION,
            'extensions' => [
                'gd' => GD_VERSION,
                'exif' => (string) phpversion('exif'),
            ],
            'packages' => $versions,
        ],
        'group' => $group,
        'cases' => $out,
    ];
    file_put_contents(
        "$outDir/$group.json",
        json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR) . "\n",
    );
}

/**
 * Generates deterministic synthetic raster source fixtures (no real photos).
 *
 * @return array<string, string>
 */
function generateSyntheticSources(string $outDir): array
{
    $result = [];

    // 1. quadrants-png: 40x20 with 4 distinct solid color quadrants.
    $gd = imagecreatetruecolor(40, 20);
    imagealphablending($gd, false);
    imagesavealpha($gd, true);
    $red = imagecolorallocatealpha($gd, 220, 40, 40, 0);
    $green = imagecolorallocatealpha($gd, 40, 200, 40, 0);
    $blue = imagecolorallocatealpha($gd, 40, 40, 220, 0);
    $yellow = imagecolorallocatealpha($gd, 220, 220, 40, 0);
    imagefilledrectangle($gd, 0, 0, 19, 9, $red);
    imagefilledrectangle($gd, 20, 0, 39, 9, $green);
    imagefilledrectangle($gd, 0, 10, 19, 19, $blue);
    imagefilledrectangle($gd, 20, 10, 39, 19, $yellow);
    ob_start();
    imagepng($gd);
    $result['quadrants-png'] = (string) ob_get_clean();

    // 2. alpha-png: 24x16 semi-transparent top half, fully transparent bottom half.
    $gd = imagecreatetruecolor(24, 16);
    imagealphablending($gd, false);
    imagesavealpha($gd, true);
    $semi = imagecolorallocatealpha($gd, 80, 120, 150, 64);
    $clear = imagecolorallocatealpha($gd, 0, 0, 0, 127);
    imagefilledrectangle($gd, 0, 0, 23, 7, $semi);
    imagefilledrectangle($gd, 0, 8, 23, 15, $clear);
    ob_start();
    imagepng($gd);
    $result['alpha-png'] = (string) ob_get_clean();

    // 3. gradient-png: 40x30 smooth luma + color gradient with high-frequency texture.
    $gd = imagecreatetruecolor(40, 30);
    imagealphablending($gd, false);
    imagesavealpha($gd, true);
    for ($y = 0; $y < 30; ++$y) {
        for ($x = 0; $x < 40; ++$x) {
            $r = min(255, 30 + $x * 4 + (($x * 13 + $y * 7) % 25));
            $g = min(255, 40 + $y * 6 + (($x * 5 + $y * 11) % 20));
            $b = min(255, 50 + ($x + $y) * 2);
            $col = imagecolorallocatealpha($gd, $r, $g, $b, 0);
            imagesetpixel($gd, $x, $y, $col);
        }
    }
    ob_start();
    imagepng($gd);
    $result['gradient-png'] = (string) ob_get_clean();

    // 4. exif6-jpeg: 40x20 JPEG with red top-left quadrant on blue background and EXIF Orientation=6.
    $gd = imagecreatetruecolor(40, 20);
    $bgBlue = imagecolorallocate($gd, 20, 40, 220);
    $fgRed = imagecolorallocate($gd, 230, 30, 30);
    imagefilledrectangle($gd, 0, 0, 39, 19, $bgBlue);
    imagefilledrectangle($gd, 0, 0, 19, 9, $fgRed);
    ob_start();
    imagejpeg($gd, null, 98);
    $jpeg = (string) ob_get_clean();
    $tiff = "II*\0" . pack('V', 8) . pack('v', 1) . pack('vvVvv', 0x0112, 3, 1, 6, 0) . pack('V', 0);
    $app1 = "Exif\0\0" . $tiff;
    $result['exif6-jpeg'] = substr($jpeg, 0, 2) . "\xFF\xE1" . pack('n', strlen($app1) + 2) . $app1 . substr($jpeg, 2);

    // 5. watermark-png: 10x10 solid magenta PNG.
    $gd = imagecreatetruecolor(10, 10);
    imagealphablending($gd, false);
    imagesavealpha($gd, true);
    $magenta = imagecolorallocatealpha($gd, 220, 20, 180, 0);
    imagefilledrectangle($gd, 0, 0, 9, 9, $magenta);
    ob_start();
    imagepng($gd);
    $result['watermark-png'] = (string) ob_get_clean();

    // 6. flat-jpeg, flat-gif, flat-webp: 24x16 solid slate-blue sources.
    $gd = imagecreatetruecolor(24, 16);
    $slate = imagecolorallocate($gd, 80, 120, 150);
    imagefilledrectangle($gd, 0, 0, 23, 15, $slate);
    ob_start();
    imagejpeg($gd, null, 95);
    $result['flat-jpeg'] = (string) ob_get_clean();

    ob_start();
    imagegif($gd);
    $result['flat-gif'] = (string) ob_get_clean();

    ob_start();
    imagewebp($gd, null, IMG_WEBP_LOSSLESS);
    $result['flat-webp'] = (string) ob_get_clean();

    foreach ($result as $name => $bytes) {
        file_put_contents("$outDir/$name.bin", $bytes);
    }

    return $result;
}

/**
 * @param array<string, mixed>  $case
 * @param array<string, string> $sources
 */
function dispatch(array $case, array $sources): mixed
{
    return match ($case['fn']) {
        'color' => (new Color((string) $case['value']))->formatted(),
        'dimension' => (static function () use ($case): ?float {
            $manager = ImageManager::usingDriver(GdDriver::class);
            $image = $manager->createImage((int) $case['width'], (int) $case['height']);
            return (new Dimension($image, (float) $case['dpr']))->get((string) $case['value']);
        })(),
        'sig_generate' => SignatureFactory::create((string) $case['key'])
            ->generateSignature((string) $case['path'], (array) $case['params']),
        'sig_add' => SignatureFactory::create((string) $case['key'])
            ->addSignature((string) $case['path'], (array) $case['params']),
        'sig_validate' => (static function () use ($case): array {
            try {
                SignatureFactory::create((string) $case['key'])
                    ->validateRequest((string) $case['path'], (array) $case['params']);
                return ['valid' => true, 'error' => null];
            } catch (SignatureException $e) {
                return ['valid' => false, 'error' => $e->getMessage()];
            }
        })(),
        'url_build' => (static function () use ($case): array {
            try {
                $builder = UrlBuilderFactory::create((string) $case['base_url'], $case['sign_key']);
                return ['url' => $builder->getUrl((string) $case['path'], (array) $case['params']), 'error' => null];
            } catch (\InvalidArgumentException $e) {
                return ['url' => null, 'error' => $e->getMessage()];
            }
        })(),
        'source_path' => withTempServer((array) ($case['config'] ?? []), $sources, static function (Server $server) use ($case): array {
            try {
                return ['path' => $server->getSourcePath((string) $case['path']), 'error' => null];
            } catch (FileNotFoundException $e) {
                return ['path' => null, 'error' => $e->getMessage()];
            }
        }),
        'cache_path' => withTempServer((array) ($case['config'] ?? []), $sources, static function (Server $server) use ($case): string {
            return $server->getCachePath((string) $case['path'], (array) ($case['params'] ?? []));
        }),
        'all_params' => withTempServer((array) ($case['config'] ?? []), $sources, static function (Server $server) use ($case): array {
            $all = $server->getAllParams((array) ($case['params'] ?? []));
            ksort($all);
            return $all;
        }),
        'server_lifecycle' => withTempServer([], $sources, static function (Server $server, string $sourceDir) use ($case, $sources): array {
            file_put_contents($sourceDir . '/' . $case['path'], $sources[$case['source']]);
            $existsBefore = $server->sourceFileExists((string) $case['path']);
            $cachedBefore = $server->cacheFileExists((string) $case['path'], (array) $case['params']);
            $cachePath = $server->makeImage((string) $case['path'], (array) $case['params']);
            $cachedAfter = $server->cacheFileExists((string) $case['path'], (array) $case['params']);
            $cachePath2 = $server->makeImage((string) $case['path'], (array) $case['params']);
            $deleted = $server->deleteCache((string) $case['path']);
            $cachedAfterDelete = $server->cacheFileExists((string) $case['path'], (array) $case['params']);
            return [
                'source_exists' => $existsBefore,
                'cached_before' => $cachedBefore,
                'cached_after' => $cachedAfter,
                'same_cache_path' => $cachePath === $cachePath2,
                'cache_path' => $cachePath,
                'deleted' => $deleted,
                'cached_after_delete' => $cachedAfterDelete,
            ];
        }),
        'delete_cache_flat_error' => withTempServer(['group_cache_in_folders' => false], $sources, static function (Server $server) use ($case): array {
            try {
                $server->deleteCache((string) $case['path']);
                return ['error' => null];
            } catch (\InvalidArgumentException $e) {
                return ['error' => $e->getMessage()];
            }
        }),
        'server_base64' => withTempServer([], $sources, static function (Server $server, string $sourceDir) use ($case, $sources): array {
            file_put_contents($sourceDir . '/' . $case['path'], $sources[$case['source']]);
            $uri = $server->getImageAsBase64((string) $case['path'], (array) $case['params']);
            [$prefix, $b64] = explode(',', $uri, 2);
            $decoded = base64_decode($b64, true);
            return [
                'prefix' => $prefix . ',',
                'facts' => binaryFacts((string) $decoded, 'image/png'),
            ];
        }),
        'server_response' => withTempServer([
            'response' => new PsrResponseFactory(new Response(), static fn ($stream) => Stream::create($stream)),
        ], $sources, static function (Server $server, string $sourceDir) use ($case, $sources): array {
            file_put_contents($sourceDir . '/' . $case['path'], $sources[$case['source']]);
            /** @var \Psr\Http\Message\ResponseInterface $response */
            $response = $server->getImageResponse((string) $case['path'], (array) $case['params']);
            $body = (string) $response->getBody();
            $expires = $response->getHeaderLine('Expires');
            return [
                'status' => $response->getStatusCode(),
                'content_type' => $response->getHeaderLine('Content-Type'),
                'content_length_matches' => $response->getHeaderLine('Content-Length') === (string) strlen($body),
                'cache_control' => $response->getHeaderLine('Cache-Control'),
                'expires_valid_gmt' => (bool) preg_match('/^[A-Z][a-z]{2}, \d{2} [A-Z][a-z]{2} \d{4} \d{2}:\d{2}:\d{2} GMT$/', $expires),
                'facts' => binaryFacts($body, $response->getHeaderLine('Content-Type')),
            ];
        }),
        'server_missing_source' => withTempServer([], $sources, static function (Server $server) use ($case): array {
            try {
                $server->makeImage((string) $case['path'], (array) $case['params']);
                return ['error' => null];
            } catch (FileNotFoundException $e) {
                return ['error' => $e->getMessage()];
            }
        }),
        'manipulate' => (static function () use ($case, $sources): array {
            $config = [];
            if (isset($case['max_image_size'])) {
                $config['max_image_size'] = (int) $case['max_image_size'];
            }
            return withTempServer($config, $sources, static function (Server $server) use ($case, $sources): array {
                try {
                    $bytes = $server->getApi()->run($sources[$case['source']], (array) $case['params']);
                    $mime = detectMime($bytes);
                    return ['error' => null, 'facts' => binaryFacts($bytes, $mime)];
                } catch (\Throwable $e) {
                    return ['error' => $e->getMessage(), 'facts' => null];
                }
            });
        })(),
        'quality_compare' => withTempServer([], $sources, static function (Server $server) use ($case, $sources): array {
            $low = $server->getApi()->run($sources[$case['source']], ['fm' => 'jpg', 'q' => '20']);
            $defaultQ = $server->getApi()->run($sources[$case['source']], ['fm' => 'jpg']);
            $invalidQ = $server->getApi()->run($sources[$case['source']], ['fm' => 'jpg', 'q' => '101']);
            $high = $server->getApi()->run($sources[$case['source']], ['fm' => 'jpg', 'q' => '95']);
            return [
                'low_smaller_than_high' => strlen($low) < strlen($high),
                'invalid_matches_default' => $defaultQ === $invalidQ,
                'default_quality' => $server->getApi()->getEncoder()->setParams([])->getQuality(),
                'invalid_neg_quality' => $server->getApi()->getEncoder()->setParams(['q' => '-1'])->getQuality(),
                'invalid_high_quality' => $server->getApi()->getEncoder()->setParams(['q' => '101'])->getQuality(),
                'float_quality' => $server->getApi()->getEncoder()->setParams(['q' => '50.50'])->getQuality(),
            ];
        }),
        default => throw new InvalidArgumentException("unknown fn {$case['fn']}"),
    };
}

/**
 * @template T
 * @param array<string, mixed>        $extraConfig
 * @param array<string, string>       $sources
 * @param callable(Server, string): T $fn
 * @return T
 */
function withTempServer(array $extraConfig, array $sources, callable $fn): mixed
{
    $base = sys_get_temp_dir() . '/glide-conf-' . bin2hex(random_bytes(8));
    $sourceDir = $base . '/source';
    $cacheDir = $base . '/cache';
    $watermarksDir = $base . '/watermarks';
    mkdir($sourceDir, 0o755, true);
    mkdir($cacheDir, 0o755, true);
    mkdir($watermarksDir, 0o755, true);
    file_put_contents($watermarksDir . '/watermark.png', $sources['watermark-png']);

    try {
        $server = ServerFactory::create(array_merge([
            'source' => $sourceDir,
            'cache' => $cacheDir,
            'watermarks' => $watermarksDir,
            'driver' => 'gd',
        ], $extraConfig));

        return $fn($server, $sourceDir);
    } finally {
        removeDir($base);
    }
}

function removeDir(string $dir): void
{
    if (!is_dir($dir)) {
        return;
    }
    $items = new RecursiveIteratorIterator(
        new RecursiveDirectoryIterator($dir, FilesystemIterator::SKIP_DOTS),
        RecursiveIteratorIterator::CHILD_FIRST,
    );
    foreach ($items as $item) {
        if ($item->isDir()) {
            rmdir($item->getPathname());
        } else {
            unlink($item->getPathname());
        }
    }
    rmdir($dir);
}

function detectMime(string $bytes): string
{
    $info = @getimagesizefromstring($bytes);
    if (is_array($info) && isset($info['mime'])) {
        return (string) $info['mime'];
    }
    return 'application/octet-stream';
}

/**
 * Extracts deterministic structural and sampled RGBA pixel facts from encoded raster bytes.
 *
 * @return array{width: int, height: int, mime: string, samples: list<list<int>>}
 */
function binaryFacts(string $bytes, string $mime): array
{
    $gd = imagecreatefromstring($bytes);
    if ($gd === false) {
        throw new RuntimeException('Failed to decode output image bytes.');
    }
    $w = imagesx($gd);
    $h = imagesy($gd);
    $points = [
        [0, 0],
        [$w - 1, 0],
        [intdiv($w, 4), intdiv($h, 4)],
        [intdiv(3 * $w, 4), intdiv($h, 4)],
        [intdiv($w, 2), intdiv($h, 2)],
        [intdiv($w, 4), intdiv(3 * $h, 4)],
        [intdiv(3 * $w, 4), intdiv(3 * $h, 4)],
        [0, $h - 1],
        [$w - 1, $h - 1],
    ];
    $samples = [];
    foreach ($points as [$x, $y]) {
        $x = max(0, min($w - 1, $x));
        $y = max(0, min($h - 1, $y));
        $rgba = imagecolorsforindex($gd, imagecolorat($gd, $x, $y));
        $samples[] = [
            $rgba['red'],
            $rgba['green'],
            $rgba['blue'],
            (int) round((127 - $rgba['alpha']) * 255 / 127),
        ];
    }

    return [
        'width' => $w,
        'height' => $h,
        'mime' => $mime,
        'samples' => $samples,
    ];
}
