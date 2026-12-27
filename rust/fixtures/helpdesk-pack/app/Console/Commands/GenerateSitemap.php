<?php

namespace App\Console\Commands;

use Illuminate\Console\Command;

class GenerateSitemap extends Command
{
    protected $signature = 'sitemap:generate';

    public function handle(): int
    {
        foreach (range(1, 30) as $page) {
            $this->writePage($page);
        }
        return 0;
    }

    private function writeChunk0(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk1(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk2(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk3(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk4(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk5(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk6(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk7(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk8(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk9(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk10(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk11(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk12(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk13(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk14(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk15(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk16(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk17(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk18(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk19(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk20(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk21(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk22(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk23(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk24(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk25(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk26(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk27(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk28(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writeChunk29(array $rows): string
    {
        $lines = array_map(fn ($row) => '<url><loc>' . e($row['loc']) . '</loc></url>', $rows);
        $body = implode(PHP_EOL, $lines);

        return '<urlset>' . PHP_EOL . $body . PHP_EOL . '</urlset>';
    }

    private function writePage(int $page): void
    {
        $this->info('page ' . $page);
    }
}
