import type { Ref } from "vue";
import { computed, onMounted, reactive, ref } from "vue";
import {
  COMPOSER_IMAGE_LIMIT,
  COMPOSER_IMAGE_MAX_BYTES,
  parseImageDataUrl,
  type ImageCandidate,
  type ImageRejection,
} from "@/components/chat/composer-images";
import { COMPOSER_FILE_LIMIT, COMPOSER_FILE_MAX_CHARS, type ComposerFile, type FileRejection } from "@/components/chat/composer-files";
import {
  COMPOSER_PDF_LIMIT,
  COMPOSER_PDF_MAX_PAGES,
  hasUnreadablePdf,
  type ComposerPdf,
  type PdfRejection,
} from "@/components/chat/composer-pdfs";
import type { ComposerToolIntent } from "@/components/chat/composer-tools";
import { commandErrorMessage, debugLog, mcpEndpoint, pickAnyFiles, readFileAttachment } from "@/contracts/commands";
import {
  addAttachments,
  addFileAttachment,
  addPdfAttachment,
  attachmentsFor,
  filesFor,
  intentsFor,
  pdfsFor,
  removeAttachment,
  removeFileAttachment,
  removePdfAttachment,
  toggleIntent,
} from "@/lib/composer-attachments";
import { t } from "@/lib/i18n";
import { isToolEnabled } from "@/lib/preferences";

export function useChatAttachments(
  draftKey: Readonly<Ref<string | null>>,
  errors: Map<string | null, string>,
) {
  /**
   * S1-S2 of `odd/tasks/composer-image-input.md`: the images attached to the draft on
   * screen. They belong to the same key the text is persisted under, so switching
   * conversations switches them too (`src/lib/composer-attachments.ts`), and they
   * live in memory only — no base64 ever reaches localStorage, a log line or SQLite.
   */
  const images = computed(() => [...attachmentsFor(draftKey.value)]);

  /**
   * S3 of `odd/tasks/composer-tools-pdf.md`: the PDFs attached to the draft on
   * screen. Same key and same memory-only lifetime as the images, so switching
   * conversations switches them too and nothing extracted ever reaches storage.
   */
  const pdfs = computed<ComposerPdf[]>(() => [...pdfsFor(draftKey.value)]);

  /** General attached files (text, code, office docs, binary references) for this draft. */
  const files = computed<ComposerFile[]>(() => [...filesFor(draftKey.value)]);

  /**
   * S2: the tool requests chosen for this draft, oldest first. They are text the
   * next turn carries, never a setting and never an execution.
   */
  const intents = computed<ComposerToolIntent[]>(() => [...intentsFor(draftKey.value)]);

  /**
   * S3: a PDF with no selectable text (a scan) cannot be sent — Nabla runs no OCR,
   * so its pages carry nothing and the composer says so instead of pretending.
   */
  const pdfUnreadable = computed(() => hasUnreadablePdf(pdfs.value));

  /** How many PDFs are being extracted right now, so the composer can say so. */
  const pdfReading = ref(0);
  // Capture the destination before any picker, disk read or clipboard await.
  const fileReads = reactive(new Map<string, number>());
  const fileReading = computed(() => fileReads.get(draftKey.value ?? "") ?? 0);
  function countRead(key: string, delta: 1 | -1) {
    const count = (fileReads.get(key) ?? 0) + delta;
    if (count > 0) fileReads.set(key, count);
    else fileReads.delete(key);
  }

  /**
   * S2 of `composer-tools-pdf.md`: whether this run bound the MCP endpoint the
   * agent's tools are published from (`web_search` and the browser's). Read once,
   * because it is a property of the process: no endpoint means the agent has
   * neither, and the menu says that instead of offering a request nothing can
   * answer — whatever `settings.json` holds.
   */
  const toolEndpointReady = ref(false);

  /**
   * S2 of `composer-tools-pdf.md`: the Browser request needs the Browser tool the
   * human turned on in Settings → Tools, read from the shared preference ref so a
   * flip in the dialog reaches the composer's `+` menu without a reload. The search
   * preference is the other switch; neither is inferred from the endpoint being up.
   */
  const browserToolEnabled = computed(() => isToolEnabled("browser"));

  /**
   * Why an image was not attached, as the human reads it. `composer-images.ts`
   * owns the bounds; this only turns a rejection into words.
   */
  function rejectionMessage(rejection: ImageRejection): string {
    switch (rejection) {
      case "too-many":
        return t("chat.composer.imageTooMany", { count: COMPOSER_IMAGE_LIMIT });
      case "too-large":
        return t("chat.composer.imageTooLarge", {
          limit: Math.round(COMPOSER_IMAGE_MAX_BYTES / (1024 * 1024)),
        });
      default:
        return t("chat.composer.imageUnsupportedType");
    }
  }

  /** Adds accepted candidates to the draft and reports the first rejection. */
  function attachCandidates(key: string, candidates: ImageCandidate[]): void {
    if (candidates.length === 0) return;
    const { added, rejection } = addAttachments(key, candidates);
    debugLog(
      `composer images: +${added}${rejection === null ? "" : ` (${rejection}, ${candidates.length} offered)`}`,
    );
    if (rejection !== null) errors.set(key, rejectionMessage(rejection));
  }

  function fileRejectionMessage(rejection: FileRejection): string {
    switch (rejection) {
      case "too-many":
      default:
        return t("chat.composer.fileTooMany", { count: COMPOSER_FILE_LIMIT });
    }
  }

  /** Why a PDF was not attached, as the human reads it. */
  function pdfRejectionMessage(rejection: PdfRejection): string {
    switch (rejection) {
      case "too-many":
        return t("chat.composer.pdfTooMany", { count: COMPOSER_PDF_LIMIT });
      case "too-many-pages":
        return t("chat.composer.pdfTooManyPages", { count: COMPOSER_PDF_MAX_PAGES });
      case "too-large":
        return t("chat.composer.pdfTooLarge");
      default:
        return t("chat.composer.pdfEmpty");
    }
  }

  /**
   * Inspects and attaches any picked or dropped files through Rust's unified
   * `readFileAttachment` command: supported images become inline images,
   * text-bearing PDFs become page-numbered PDF attachments, and every other file
   * attaches as text or a path-backed binary reference.
   */
  async function addAnyFilePaths(paths: string[], key = draftKey.value): Promise<void> {
    if (key === null || paths.length === 0) return;
    const imageCandidates: ImageCandidate[] = [];
    for (const path of paths) {
      countRead(key, 1);
      try {
        const inspected = await readFileAttachment(path);
        if (inspected.kind === "image" && inspected.image !== null) {
          imageCandidates.push({
            name: inspected.image.name,
            mimeType: inspected.image.mimeType,
            data: inspected.image.data,
          });
        } else if (inspected.kind === "pdf" && inspected.pdf !== null) {
          const { added, rejection } = addPdfAttachment(key, inspected.pdf);
          debugLog(
            `composer pdf: +${added} pages=${inspected.pdf.pageCount} hasText=${inspected.pdf.hasText}${rejection === null ? "" : ` (${rejection})`}`,
          );
          if (rejection !== null) errors.set(key, pdfRejectionMessage(rejection));
        } else {
          const { added, rejection } = addFileAttachment(key, {
            name: inspected.name,
            path: inspected.path,
            mimeType: inspected.mimeType,
            byteLength: inspected.byteLength,
            kind: inspected.kind === "text" ? "text" : "binary",
            content: inspected.content,
            truncated: inspected.truncated,
            note: inspected.note,
          });
          debugLog(
            `composer file: +${added} kind=${inspected.kind} mime=${inspected.mimeType}${rejection === null ? "" : ` (${rejection})`}`,
          );
          if (rejection !== null) errors.set(key, fileRejectionMessage(rejection));
        }
      } catch (cause) {
        errors.set(key, commandErrorMessage(cause));
      } finally {
        countRead(key, -1);
      }
    }
    attachCandidates(key, imageCandidates);
  }

  /** Opens the unfiltered system file picker so any file can be attached. */
  async function handlePickFiles(): Promise<void> {
    const key = draftKey.value;
    errors.delete(key);
    try {
      await addAnyFilePaths(await pickAnyFiles(), key);
    } catch (cause) {
      errors.set(key, commandErrorMessage(cause));
    }
  }

  /** S3: the PDF chip's own undo — the document simply was not sent. */
  function handleRemovePdf(id: string): void {
    removePdfAttachment(draftKey.value, id);
  }

  /** Removes one general attached file from the current draft. */
  function handleRemoveFile(id: string): void {
    removeFileAttachment(draftKey.value, id);
  }

  /** S2: adds or removes one tool request of this draft; nothing else happens. */
  function handleToggleIntent(intent: ComposerToolIntent): void {
    toggleIntent(draftKey.value, intent);
    debugLog(`composer tool request: ${intent} ${intents.value.includes(intent) ? "on" : "off"}`);
  }

  /** Reads one pasted `Blob` as the data url `parseImageDataUrl` expects. */
  function readFileAsDataUrl(file: Blob): Promise<string | null> {
    return new Promise((resolve) => {
      const reader = new FileReader();
      reader.onerror = () => resolve(null);
      reader.onload = () =>
        resolve(typeof reader.result === "string" ? reader.result : null);
      reader.readAsDataURL(file);
    });
  }

  /** S1: a screenshot pasted into the composer (text pastes keep their path). */
  async function handlePasteImages(files: File[]): Promise<void> {
    const key = draftKey.value;
    if (key === null) return;
    const candidates: ImageCandidate[] = [];
    for (const file of files) {
      const url = await readFileAsDataUrl(file);
      const image = url === null ? null : parseImageDataUrl(url);
      if (image === null) {
        errors.set(key, t("chat.composer.imageUnsupportedType"));
        continue;
      }
      candidates.push({ name: file.name, mimeType: image.mimeType, data: image.data });
    }
    attachCandidates(key, candidates);
  }

  /** Pasted non-image files from the clipboard (when no plain text was pasted). */
  async function handlePasteFiles(pastedFiles: File[]): Promise<void> {
    const key = draftKey.value;
    if (key === null) return;
    for (const file of pastedFiles) {
      countRead(key, 1);
      try {
        const headSlice = await file.slice(0, 8192).arrayBuffer();
        const headBytes = new Uint8Array(headSlice);
        const isBinary = headBytes.includes(0);
        let content: string | null = null;
        let truncated = false;
        if (!isBinary) {
          const textSlice = file.slice(0, COMPOSER_FILE_MAX_CHARS);
          content = await textSlice.text();
          truncated = file.size > COMPOSER_FILE_MAX_CHARS;
        }
        const { rejection } = addFileAttachment(key, {
          name: file.name || "pasted-file",
          path: null,
          mimeType: file.type || (isBinary ? "application/octet-stream" : "text/plain"),
          byteLength: file.size,
          kind: isBinary ? "binary" : "text",
          content,
          truncated,
          note: isBinary
            ? "Pasted binary file (no disk path available; only metadata attached)"
            : null,
        });
        if (rejection !== null) errors.set(key, fileRejectionMessage(rejection));
      } catch (cause) {
        errors.set(key, commandErrorMessage(cause));
      } finally {
        countRead(key, -1);
      }
    }
  }

  /** Files dropped on the composer, classified through the same unified path as the picker. */
  function handleDropFiles(paths: string[]): void {
    void addAnyFilePaths(paths);
  }

  /** S1: the preview's own undo — the image simply was not sent. */
  function handleRemoveImage(id: string): void {
    removeAttachment(draftKey.value, id);
  }

  onMounted(() => {
    // S2: whether this run bound the MCP endpoint the agent's tools come from.
    // Read once — it is a property of the process, not of the turn — and a failure
    // answers "no tools", never a promise.
    void mcpEndpoint()
      .then((endpoint) => {
        toolEndpointReady.value = endpoint !== null;
      })
      .catch(() => {
        toolEndpointReady.value = false;
      });
  });

  return {
    images,
    pdfs,
    files,
    intents,
    pdfUnreadable,
    pdfReading,
    fileReading,
    toolEndpointReady,
    browserToolEnabled,
    handlePickFiles,
    handleRemovePdf,
    handleRemoveFile,
    handleToggleIntent,
    handlePasteImages,
    handlePasteFiles,
    handleDropFiles,
    handleRemoveImage,
  };
}
