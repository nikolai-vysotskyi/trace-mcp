<?php

namespace App\Models\Support;

use App\Models\User\User;
use Illuminate\Database\Eloquent\Model;

class Queue extends Model
{
    public function tickets()
    {
        return $this->hasMany(Ticket::class);
    }

    public function collaborators()
    {
        return $this->belongsToMany(User::class, 'queue_collaborators');
    }

    public function setLabel0Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_0'] = null;
            return;
        }
        $this->attributes['label_0'] = mb_substr($clean, 0, 80);
    }

    public function setLabel1Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_1'] = null;
            return;
        }
        $this->attributes['label_1'] = mb_substr($clean, 0, 81);
    }

    public function setLabel2Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_2'] = null;
            return;
        }
        $this->attributes['label_2'] = mb_substr($clean, 0, 82);
    }

    public function setLabel3Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_3'] = null;
            return;
        }
        $this->attributes['label_3'] = mb_substr($clean, 0, 83);
    }

    public function setLabel4Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_4'] = null;
            return;
        }
        $this->attributes['label_4'] = mb_substr($clean, 0, 84);
    }

    public function setLabel5Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_5'] = null;
            return;
        }
        $this->attributes['label_5'] = mb_substr($clean, 0, 85);
    }

    public function setLabel6Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_6'] = null;
            return;
        }
        $this->attributes['label_6'] = mb_substr($clean, 0, 86);
    }

    public function setLabel7Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_7'] = null;
            return;
        }
        $this->attributes['label_7'] = mb_substr($clean, 0, 87);
    }

    public function setLabel8Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_8'] = null;
            return;
        }
        $this->attributes['label_8'] = mb_substr($clean, 0, 88);
    }

    public function setLabel9Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_9'] = null;
            return;
        }
        $this->attributes['label_9'] = mb_substr($clean, 0, 89);
    }

    public function setLabel10Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_10'] = null;
            return;
        }
        $this->attributes['label_10'] = mb_substr($clean, 0, 90);
    }

    public function setLabel11Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_11'] = null;
            return;
        }
        $this->attributes['label_11'] = mb_substr($clean, 0, 91);
    }

    public function setLabel12Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_12'] = null;
            return;
        }
        $this->attributes['label_12'] = mb_substr($clean, 0, 92);
    }

    public function setLabel13Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_13'] = null;
            return;
        }
        $this->attributes['label_13'] = mb_substr($clean, 0, 93);
    }

    public function setLabel14Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_14'] = null;
            return;
        }
        $this->attributes['label_14'] = mb_substr($clean, 0, 94);
    }

    public function setLabel15Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_15'] = null;
            return;
        }
        $this->attributes['label_15'] = mb_substr($clean, 0, 95);
    }

    public function setLabel16Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_16'] = null;
            return;
        }
        $this->attributes['label_16'] = mb_substr($clean, 0, 96);
    }

    public function setLabel17Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_17'] = null;
            return;
        }
        $this->attributes['label_17'] = mb_substr($clean, 0, 97);
    }

    public function setLabel18Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_18'] = null;
            return;
        }
        $this->attributes['label_18'] = mb_substr($clean, 0, 98);
    }

    public function setLabel19Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_19'] = null;
            return;
        }
        $this->attributes['label_19'] = mb_substr($clean, 0, 99);
    }

    public function setLabel20Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_20'] = null;
            return;
        }
        $this->attributes['label_20'] = mb_substr($clean, 0, 100);
    }

    public function setLabel21Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_21'] = null;
            return;
        }
        $this->attributes['label_21'] = mb_substr($clean, 0, 101);
    }

    public function setLabel22Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_22'] = null;
            return;
        }
        $this->attributes['label_22'] = mb_substr($clean, 0, 102);
    }

    public function setLabel23Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_23'] = null;
            return;
        }
        $this->attributes['label_23'] = mb_substr($clean, 0, 103);
    }

    public function setLabel24Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_24'] = null;
            return;
        }
        $this->attributes['label_24'] = mb_substr($clean, 0, 104);
    }

    public function setLabel25Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_25'] = null;
            return;
        }
        $this->attributes['label_25'] = mb_substr($clean, 0, 105);
    }

    public function setLabel26Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_26'] = null;
            return;
        }
        $this->attributes['label_26'] = mb_substr($clean, 0, 106);
    }

    public function setLabel27Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_27'] = null;
            return;
        }
        $this->attributes['label_27'] = mb_substr($clean, 0, 107);
    }

    public function setLabel28Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_28'] = null;
            return;
        }
        $this->attributes['label_28'] = mb_substr($clean, 0, 108);
    }

    public function setLabel29Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_29'] = null;
            return;
        }
        $this->attributes['label_29'] = mb_substr($clean, 0, 109);
    }

    public function setLabel30Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_30'] = null;
            return;
        }
        $this->attributes['label_30'] = mb_substr($clean, 0, 110);
    }

    public function setLabel31Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_31'] = null;
            return;
        }
        $this->attributes['label_31'] = mb_substr($clean, 0, 111);
    }

    public function setLabel32Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_32'] = null;
            return;
        }
        $this->attributes['label_32'] = mb_substr($clean, 0, 112);
    }

    public function setLabel33Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_33'] = null;
            return;
        }
        $this->attributes['label_33'] = mb_substr($clean, 0, 113);
    }

    public function setLabel34Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_34'] = null;
            return;
        }
        $this->attributes['label_34'] = mb_substr($clean, 0, 114);
    }

    public function setLabel35Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_35'] = null;
            return;
        }
        $this->attributes['label_35'] = mb_substr($clean, 0, 115);
    }

    public function setLabel36Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_36'] = null;
            return;
        }
        $this->attributes['label_36'] = mb_substr($clean, 0, 116);
    }

    public function setLabel37Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_37'] = null;
            return;
        }
        $this->attributes['label_37'] = mb_substr($clean, 0, 117);
    }

    public function setLabel38Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_38'] = null;
            return;
        }
        $this->attributes['label_38'] = mb_substr($clean, 0, 118);
    }

    public function setLabel39Attribute($value): void
    {
        $clean = trim(strip_tags((string) $value));
        if ($clean === '') {
            $this->attributes['label_39'] = null;
            return;
        }
        $this->attributes['label_39'] = mb_substr($clean, 0, 119);
    }
}
