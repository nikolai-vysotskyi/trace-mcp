<?php

namespace App\Models\User;

use Illuminate\Database\Eloquent\Model;

class User extends Model
{
    public function addons()
    {
        return $this->hasMany(Addon::class);
    }

    public function plan()
    {
        return $this->hasOne(Plan::class);
    }

    public function payments()
    {
        return $this->hasMany(Payment::class);
    }

    public function computeHasPlan(): bool
    {
        if ($this->plan && $this->plan->expires_at->isFuture()) {
            return true;
        }

        return $this->payments->where('refunded', false)->sum('amount') > 0;
    }

    public function setProfile0Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_0'] = null;
            return;
        }
        $this->attributes['profile_0'] = mb_substr($clean, 0, 80);
    }

    public function setProfile1Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_1'] = null;
            return;
        }
        $this->attributes['profile_1'] = mb_substr($clean, 0, 81);
    }

    public function setProfile2Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_2'] = null;
            return;
        }
        $this->attributes['profile_2'] = mb_substr($clean, 0, 82);
    }

    public function setProfile3Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_3'] = null;
            return;
        }
        $this->attributes['profile_3'] = mb_substr($clean, 0, 83);
    }

    public function setProfile4Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_4'] = null;
            return;
        }
        $this->attributes['profile_4'] = mb_substr($clean, 0, 84);
    }

    public function setProfile5Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_5'] = null;
            return;
        }
        $this->attributes['profile_5'] = mb_substr($clean, 0, 85);
    }

    public function setProfile6Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_6'] = null;
            return;
        }
        $this->attributes['profile_6'] = mb_substr($clean, 0, 86);
    }

    public function setProfile7Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_7'] = null;
            return;
        }
        $this->attributes['profile_7'] = mb_substr($clean, 0, 87);
    }

    public function setProfile8Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_8'] = null;
            return;
        }
        $this->attributes['profile_8'] = mb_substr($clean, 0, 88);
    }

    public function setProfile9Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_9'] = null;
            return;
        }
        $this->attributes['profile_9'] = mb_substr($clean, 0, 89);
    }

    public function setProfile10Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_10'] = null;
            return;
        }
        $this->attributes['profile_10'] = mb_substr($clean, 0, 90);
    }

    public function setProfile11Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_11'] = null;
            return;
        }
        $this->attributes['profile_11'] = mb_substr($clean, 0, 91);
    }

    public function setProfile12Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_12'] = null;
            return;
        }
        $this->attributes['profile_12'] = mb_substr($clean, 0, 92);
    }

    public function setProfile13Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_13'] = null;
            return;
        }
        $this->attributes['profile_13'] = mb_substr($clean, 0, 93);
    }

    public function setProfile14Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_14'] = null;
            return;
        }
        $this->attributes['profile_14'] = mb_substr($clean, 0, 94);
    }

    public function setProfile15Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_15'] = null;
            return;
        }
        $this->attributes['profile_15'] = mb_substr($clean, 0, 95);
    }

    public function setProfile16Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_16'] = null;
            return;
        }
        $this->attributes['profile_16'] = mb_substr($clean, 0, 96);
    }

    public function setProfile17Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_17'] = null;
            return;
        }
        $this->attributes['profile_17'] = mb_substr($clean, 0, 97);
    }

    public function setProfile18Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_18'] = null;
            return;
        }
        $this->attributes['profile_18'] = mb_substr($clean, 0, 98);
    }

    public function setProfile19Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['profile_19'] = null;
            return;
        }
        $this->attributes['profile_19'] = mb_substr($clean, 0, 99);
    }
}
