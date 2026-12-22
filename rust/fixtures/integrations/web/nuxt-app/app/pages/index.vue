<template>
  <div>
    <AppHeader />
    <CheckboxInput />
  </div>
</template>

<script setup lang="ts">
import AppHeader from '~/components/AppHeader.vue';
const { data: users } = await useFetch('/api/users');
</script>
