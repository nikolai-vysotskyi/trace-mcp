<script setup lang="ts">
import { useI18n } from '../composables/useI18n';
defineProps<{ user: string; count?: number }>();
defineEmits<{ (e: 'select'): void }>();
const { t } = useI18n();
</script>

<template>
  <div class="card">
    <user-badge :name="user" />
    <span>{{ t('title') }}</span>
  </div>
</template>
