<?php

namespace App\Console\Commands;

use App\Models\User\User;
use Illuminate\Console\Command;

class GenerateUserSeo extends Command
{
    protected $signature = 'seo:generate-users {--limit=100}';

    protected $description = 'Generate SEO titles and descriptions for user pages';

    public function handle(): int
    {
        $limit = (int) $this->option('limit');

        User::query()
            ->where('role', '!=', 'admin')
            ->orderBy('id')
            ->limit($limit)
            ->each(function (User $user) {
                $this->line('SEO for user ' . $user->id . ': ' . $this->buildSeoTitle($user));
            });

        return self::SUCCESS;
    }

    private function buildSeoTitle(User $user): string
    {
        $name = $user->display_name ?? $user->real_name ?? $user->name ?? 'Организатор';

        return $name . ' — мероприятия и события';
    }

    private function buildSeoBlock0(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock1(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock2(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock3(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock4(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock5(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock6(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock7(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock8(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock9(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock10(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock11(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock12(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock13(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock14(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock15(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock16(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock17(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock18(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock19(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock20(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock21(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock22(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock23(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock24(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock25(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock26(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock27(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }


    private function buildSeoBlock28(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 2));
    }


    private function buildSeoBlock29(array $context): string
    {
        $title = $context['title'] ?? 'Мероприятия';
        $city = $context['city'] ?? 'Россия';
        $parts = [$title, $city, 'события и билеты'];

        return implode(' — ', array_slice($parts, 0, 3));
    }

}
