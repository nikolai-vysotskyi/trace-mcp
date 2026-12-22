<script setup lang="ts">
import { ref } from 'vue';
import UserCard from './UserCard.vue';

defineProps<{ users: User[]; title: string }>();
defineEmits<{ (e: 'select', id: number): void }>();
defineExpose({ refresh });

const count = ref(0);
function refresh() {
  return count.value;
}
</script>

<template>
  <div>
    <UserCard v-for="user in users" :key="user.id" :user="user" />
    <el-button @click="count++">{{ title }}</el-button>
    <template v-if="count"><span>Nested</span></template>
  </div>
</template>

<style scoped>
.user-list { display: grid; }
</style>
