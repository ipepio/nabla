<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { ShieldCheckIcon } from "@lucide/vue";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { getPermissionMode } from "@/contracts/commands";
import type { PermissionMode, TaskAccess } from "@/contracts/types";
import { locale, t } from "@/lib/i18n";

const props = defineProps<{ modelValue: TaskAccess | null; disabled: boolean }>();
const emit = defineEmits<{ 'update:modelValue': [value: TaskAccess | null] }>();
const es = computed(() => locale.value === 'es');
const profile = ref<PermissionMode | null>(null);
const modes = ['read', 'write', 'yolo'] as const;
const choices = computed(() => ({
  block: es.value ? 'Bloquear si hace falta permiso' : 'Block if approval is required',
  ask: es.value ? 'Pedir permiso cuando sea necesario' : 'Ask when approval is required',
  always: es.value ? 'Preguntar antes de cada cambio o comando' : 'Ask before every change or command',
}));
const search = 'mcp__nabla_browser__web_search';
const label = (mode: PermissionMode) => t(`chat.permissionMode.${mode}`);
const external = computed(() => (props.modelValue?.mcpTools ?? []).filter(tool => tool !== search));
const web = computed(() => props.modelValue?.mcpTools.includes(search) ?? false);
const effective = computed(() => {
  const task = props.modelValue?.mode;
  if (!task || !profile.value) return null;
  return modes.indexOf(profile.value) < modes.indexOf(task) ? profile.value : task;
});
function modeChanged(value: unknown) {
  if (value === 'none') return emit('update:modelValue', null);
  if (value !== 'read' && value !== 'write' && value !== 'yolo') return;
  const current = props.modelValue;
  emit('update:modelValue', {
    mode: value, approval: current?.approval ?? 'ask',
    mcpTools: value === 'read' ? (web.value ? [search] : []) : [...(current?.mcpTools ?? [])],
  });
}
function changeApproval(value: unknown) {
  if (!props.modelValue || (value !== 'ask' && value !== 'always' && value !== 'block')) return;
  emit('update:modelValue', { ...props.modelValue, approval: value });
}
function changeMcp(names: string[], useWeb: boolean) {
  if (!props.modelValue) return;
  const tools = names.map(name => name.trim()).filter(Boolean);
  if (useWeb) tools.push(search);
  emit('update:modelValue', { ...props.modelValue, mcpTools: [...new Set(tools)] });
}
onMounted(async () => {
  try { profile.value = await getPermissionMode(); } catch { profile.value = null; }
});
</script>

<template>
  <fieldset class="space-y-2.5 rounded-lg border p-3 text-xs" :disabled="disabled">
    <legend class="flex items-center gap-1.5 px-1 font-medium">
      <ShieldCheckIcon class="size-4" />{{ es ? 'Permisos de la tarea' : 'Task permissions' }}
    </legend>
    <Select :model-value="modelValue?.mode ?? 'none'" :disabled="disabled" @update:model-value="modeChanged">
      <SelectTrigger class="w-full text-xs" :aria-label="es ? 'Acceso' : 'Access'"><SelectValue /></SelectTrigger>
      <SelectContent>
        <SelectItem value="none">{{ es ? 'Sin herramientas de trabajo' : 'No work tools' }}</SelectItem>
        <SelectItem v-for="mode in modes" :key="mode" :value="mode">{{ label(mode) }}</SelectItem>
      </SelectContent>
    </Select>
    <template v-if="modelValue">
      <p class="text-muted-foreground">{{ t(`chat.permissionMode.${modelValue.mode}Hint`) }}</p>
      <p>{{ es ? 'Límite actual de Nabla' : 'Current Nabla ceiling' }}: {{ profile ? label(profile) : '—' }} ·
        {{ es ? 'Acceso efectivo' : 'Effective access' }}: {{ effective ? label(effective) : '—' }}</p>
      <template v-if="modelValue.mode !== 'read'">
        <Select :model-value="modelValue.approval" :disabled="disabled" @update:model-value="changeApproval">
          <SelectTrigger class="w-full text-xs" :aria-label="es ? 'Autorización' : 'Approval'"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem v-for="(text, key) in choices" :key="key" :value="key">{{ text }}</SelectItem>
          </SelectContent>
        </Select>
        <p class="text-muted-foreground">{{ es ? 'Los permisos se comprueban en cada llamada. Si debe preguntar, la tarea espera en su propia sesión hasta que respondas o venza el plazo.' : 'Permissions are checked on each call. If approval is required, the task waits in its session until you answer or the deadline expires.' }}</p>
        <p class="text-warning">{{ es ? 'Los comandos se ejecutan como tu usuario, sin aislamiento del sistema. YOLO puede ejecutarlos sin preguntar. Solo para tareas de confianza.' : 'Commands run as your OS user, not in a sandbox. YOLO can run them without asking. Use only for trusted tasks.' }}</p>
      </template>
      <label class="flex items-center gap-2">
        <input type="checkbox" :checked="web" @change="changeMcp(external, !web)" />
        {{ es ? 'Búsqueda web de Nabla (MCP)' : 'Nabla web search (MCP)' }}
      </label>
      <p v-if="modelValue.mcpTools.length" class="text-warning">
        {{ es ? 'Al activar MCP, Pi conecta los servidores habilitados del perfil. Solo se autorizan las herramientas indicadas.' : 'Enabling MCP connects the enabled profile servers. Only the listed tools are authorized.' }}
      </p>
      <details v-if="modelValue.mode !== 'read'" class="space-y-1.5">
        <summary class="cursor-pointer">{{ es ? 'Herramientas MCP externas' : 'External MCP tools' }}</summary>
        <p class="text-muted-foreground">{{ es ? 'Nombres exactos separados por comas. Pi conectará los servidores del perfil. Las herramientas de la ventana activa no están disponibles.' : 'Exact comma-separated names. Pi will connect profile servers. Foreground desktop tools are unavailable.' }}</p>
        <Input :default-value="external.join(', ')" placeholder="mcp__server__tool" aria-label="MCP"
          @update:model-value="value => changeMcp(String(value).split(','), web)" />
      </details>
    </template>
  </fieldset>
</template>
