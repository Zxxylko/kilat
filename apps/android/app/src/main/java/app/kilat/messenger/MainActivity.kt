package app.kilat.messenger

import android.graphics.Bitmap
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.kilat_core.*
import java.text.SimpleDateFormat
import java.util.*

/**
 * Kilat Android — Native Kotlin + Jetpack Compose companion powered by `kilat-core` (Rust + UniFFI).
 * Supports QR & 8-char phone pairing, E2EE chat, Cyber Shield, Safe Vault, and Kilat Together cards.
 */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dataDir = filesDir.resolve("kilat-default").apply { mkdirs() }.absolutePath
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                KilatAndroidApp(dataDir = dataDir)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun KilatAndroidApp(dataDir: String) {
    val scope = rememberCoroutineScope()
    var client by remember { mutableStateOf<KilatClient?>(null) }
    var snapshot by remember { mutableStateOf<WaSessionSnapshot?>(null) }
    var chats by remember { mutableStateOf<List<WaChat>>(emptyList()) }
    var selectedChat by remember { mutableStateOf<WaChat?>(null) }
    var messages by remember { mutableStateOf<List<WaMessage>>(emptyList()) }
    var searchQuery by remember { mutableStateOf("") }
    var phoneInput by remember { mutableStateOf("") }
    var errorText by remember { mutableStateOf<String?>(null) }
    var showVault by remember { mutableStateOf(false) }
    var vaultItems by remember { mutableStateOf<List<VaultItem>>(emptyList()) }
    var showTogether by remember { mutableStateOf(false) }
    var activeTrust by remember { mutableStateOf<CallerTrustReport?>(null) }

    // Bootstrap KilatClient + realtime update loop
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) {
            try {
                val c = KilatClient.openWithKeychain("default", dataDir)
                client = c
                val initial = c.startWhatsapp(false)
                snapshot = initial
                chats = runCatching { c.listWhatsappChats() }.getOrDefault(emptyList())

                var rev = initial.revision
                while (isActive) {
                    val next = c.waitForWhatsappUpdate(rev, 25_000UL)
                    rev = next.revision
                    snapshot = next
                    if (next.phase == "connected" || next.phase == "syncing") {
                        chats = runCatching { c.listWhatsappChats() }.getOrDefault(chats)
                        val cur = selectedChat
                        if (cur != null) {
                            messages = runCatching {
                                c.listWhatsappMessages(cur.jid, 50U, null)
                            }.getOrDefault(messages)
                        }
                    }
                }
            } catch (t: Throwable) {
                errorText = t.message ?: "Gagal memulai kilat-core"
            }
        }
    }

    // Load messages & Cyber Shield trust when opening a chat
    LaunchedEffect(selectedChat?.jid) {
        val c = client ?: return@LaunchedEffect
        val chat = selectedChat ?: return@LaunchedEffect
        withContext(Dispatchers.IO) {
            messages = runCatching { c.listWhatsappMessages(chat.jid, 50U, null) }.getOrDefault(emptyList())
            activeTrust = runCatching { c.evaluateCallerTrust(chat.jid) }.getOrNull()
            runCatching { c.markWhatsappChatRead(chat.jid) }
            chats = runCatching { c.listWhatsappChats() }.getOrDefault(chats)
        }
    }

    val phase = snapshot?.phase ?: "connecting"
    val isReady = phase == "connected" || phase == "syncing" || chats.isNotEmpty()

    if (!isReady) {
        PairingScreen(
            snapshot = snapshot,
            phoneInput = phoneInput,
            errorText = errorText,
            onPhoneChange = { phoneInput = it },
            onRequestPairCode = {
                val c = client ?: return@PairingScreen
                scope.launch(Dispatchers.IO) {
                    runCatching {
                        snapshot = c.startWhatsappPairCode(phoneInput.trim())
                    }.onFailure { errorText = it.message }
                }
            },
            onRefreshQr = {
                val c = client ?: return@PairingScreen
                scope.launch(Dispatchers.IO) {
                    runCatching {
                        snapshot = c.startWhatsapp(true)
                    }.onFailure { errorText = it.message }
                }
            }
        )
        return
    }

    if (showVault) {
        LaunchedEffect(Unit) {
            val c = client ?: return@LaunchedEffect
            withContext(Dispatchers.IO) {
                vaultItems = runCatching { c.listVaultItems("all", "") }.getOrDefault(emptyList())
            }
        }
        VaultScreen(items = vaultItems, onBack = { showVault = false })
        return
    }

    val currentChat = selectedChat
    if (currentChat != null) {
        ChatDetailScreen(
            chat = currentChat,
            messages = messages,
            trust = activeTrust,
            onBack = { selectedChat = null },
            onOpenTogether = { showTogether = true },
            onSendText = { text ->
                val c = client ?: return@ChatDetailScreen
                scope.launch(Dispatchers.IO) {
                    runCatching {
                        c.sendWhatsappText(currentChat.jid, text)
                        messages = c.listWhatsappMessages(currentChat.jid, 50U, null)
                        chats = c.listWhatsappChats()
                    }.onFailure { errorText = it.message }
                }
            }
        )
        if (showTogether) {
            KilatTogetherDialog(
                onDismiss = { showTogether = false },
                onSendToken = { token ->
                    val c = client ?: return@KilatTogetherDialog
                    showTogether = false
                    scope.launch(Dispatchers.IO) {
                        runCatching {
                            c.sendWhatsappText(currentChat.jid, token)
                            messages = c.listWhatsappMessages(currentChat.jid, 50U, null)
                        }
                    }
                }
            )
        }
    } else {
        ChatListScreen(
            chats = chats,
            searchQuery = searchQuery,
            phase = phase,
            errorText = errorText,
            onSearchChange = { searchQuery = it },
            onSelectChat = { selectedChat = it },
            onOpenVault = { showVault = true }
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PairingScreen(
    snapshot: WaSessionSnapshot?,
    phoneInput: String,
    errorText: String?,
    onPhoneChange: (String) -> Unit,
    onRequestPairCode: () -> Unit,
    onRefreshQr: () -> Unit
) {
    Scaffold(topBar = { TopAppBar(title = { Text("Tautkan Kilat") }) }) { pad ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(pad)
                .padding(20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Text(
                "Tautkan lewat kode 8 digit (paling mudah di HP yang sama) atau scan QR dari perangkat lain.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )

            OutlinedTextField(
                value = phoneInput,
                onValueChange = onPhoneChange,
                label = { Text("Nomor WhatsApp (mis. 62812...)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth()
            )

            Button(
                onClick = onRequestPairCode,
                enabled = phoneInput.trim().length >= 9,
                modifier = Modifier.fillMaxWidth()
            ) {
                Text("Minta Kode Tautan 8 Digit")
            }

            snapshot?.pairCode?.takeIf { it.isNotBlank() }?.let { code ->
                Surface(
                    tonalElevation = 3.dp,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        horizontalAlignment = Alignment.CenterHorizontally
                    ) {
                        Text("Masukkan kode ini di WhatsApp -> Perangkat Tertaut:", style = MaterialTheme.typography.labelMedium)
                        Spacer(Modifier.height(6.dp))
                        Text(code, fontSize = 26.sp, fontWeight = FontWeight.Bold)
                    }
                }
            }

            snapshot?.qrCode?.takeIf { it.isNotBlank() }?.let { qr ->
                val bmp = remember(qr) { renderQrBitmap(qr, 512) }
                if (bmp != null) {
                    Image(
                        bitmap = bmp.asImageBitmap(),
                        contentDescription = "QR Pairing",
                        modifier = Modifier
                            .size(210.dp)
                            .clip(RoundedCornerShape(12.dp))
                            .background(Color.White)
                            .padding(8.dp)
                    )
                }
            }

            TextButton(onClick = onRefreshQr) {
                Text("Muat Ulang QR (${snapshot?.phase ?: "connecting"})")
            }

            if (!errorText.isNullOrBlank()) {
                Text(errorText, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatListScreen(
    chats: List<WaChat>,
    searchQuery: String,
    phase: String,
    errorText: String?,
    onSearchChange: (String) -> Unit,
    onSelectChat: (WaChat) -> Unit,
    onOpenVault: () -> Unit
) {
    val filtered = remember(chats, searchQuery) {
        val q = searchQuery.trim().lowercase()
        if (q.isEmpty()) chats.filter { !it.archived }
        else chats.filter {
            it.title.lowercase().contains(q) || (it.lastPreview?.lowercase()?.contains(q) == true)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text("Kilat", fontWeight = FontWeight.Bold)
                        Text(
                            if (phase == "syncing") "Menyinkronkan..." else "E2EE SQLCipher",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                },
                actions = {
                    IconButton(onClick = onOpenVault) {
                        Icon(Icons.Default.Lock, contentDescription = "Safe Vault")
                    }
                }
            )
        }
    ) { pad ->
        Column(modifier = Modifier.fillMaxSize().padding(pad)) {
            OutlinedTextField(
                value = searchQuery,
                onValueChange = onSearchChange,
                placeholder = { Text("Cari chat...") },
                singleLine = true,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 6.dp)
            )
            if (!errorText.isNullOrBlank()) {
                Text(
                    errorText,
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp)
                )
            }
            LazyColumn(modifier = Modifier.fillMaxSize()) {
                items(filtered, key = { it.jid }) { chat ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectChat(chat) }
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Box(
                            modifier = Modifier
                                .size(42.dp)
                                .clip(CircleShape)
                                .background(MaterialTheme.colorScheme.primaryContainer),
                            contentAlignment = Alignment.Center
                        ) {
                            Text(
                                chat.title.take(2).uppercase(),
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onPrimaryContainer
                            )
                        }
                        Spacer(Modifier.width(12.dp))
                        Column(modifier = Modifier.weight(1f)) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(
                                    chat.title,
                                    fontWeight = FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f, fill = false)
                                )
                                if (chat.pinned) {
                                    Spacer(Modifier.width(4.dp))
                                    Icon(Icons.Default.PushPin, contentDescription = null, modifier = Modifier.size(13.dp))
                                }
                            }
                            Text(
                                friendlyPreview(chat.lastPreview ?: "Percakapan E2EE"),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        if (chat.unreadCount > 0L) {
                            Badge { Text("${chat.unreadCount}") }
                        }
                    }
                    HorizontalDivider(thickness = 0.5.dp)
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatDetailScreen(
    chat: WaChat,
    messages: List<WaMessage>,
    trust: CallerTrustReport?,
    onBack: () -> Unit,
    onOpenTogether: () -> Unit,
    onSendText: (String) -> Unit
) {
    var draft by remember { mutableStateOf("") }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = {
                    Column {
                        Text(chat.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 16.sp)
                        if (trust != null) {
                            Text(
                                "Cyber Shield: ${trust.score}/100 (${trust.level})",
                                style = MaterialTheme.typography.labelSmall,
                                color = when (trust.level) {
                                    "trusted" -> Color(0xFF4CAF50)
                                    "danger" -> Color(0xFFEF5350)
                                    else -> Color(0xFFFFA726)
                                }
                            )
                        }
                    }
                },
                actions = {
                    IconButton(onClick = onOpenTogether) {
                        Icon(Icons.Default.Favorite, contentDescription = "Kilat Together", tint = Color(0xFFEC407A))
                    }
                }
            )
        }
    ) { pad ->
        Column(modifier = Modifier.fillMaxSize().padding(pad)) {
            LazyColumn(
                modifier = Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
                contentPadding = PaddingValues(vertical = 8.dp)
            ) {
                items(messages, key = { it.id }) { msg ->
                    val isMe = msg.isFromMe
                    val body = msg.deletedOriginalBody ?: msg.bodyText
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = if (isMe) Arrangement.End else Arrangement.Start
                    ) {
                        val isKilat = body.trim().startsWith("[KILAT:") && body.trim().endsWith("]")
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = when {
                                isKilat -> Color(0x33EC407A)
                                isMe -> MaterialTheme.colorScheme.primary
                                else -> MaterialTheme.colorScheme.surfaceVariant
                            },
                            modifier = Modifier.widthIn(max = 290.dp)
                        ) {
                            Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) {
                                if (msg.deletedOriginalBody != null) {
                                    Text(
                                        "Anti-Delete Vault",
                                        fontSize = 10.sp,
                                        color = Color(0xFFFFB74D),
                                        fontWeight = FontWeight.SemiBold
                                    )
                                }
                                Text(
                                    if (isKilat) friendlyPreview(body) else body,
                                    color = if (isMe && !isKilat) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
                                    fontSize = 14.sp
                                )
                                Text(
                                    formatTime(msg.timestamp),
                                    fontSize = 10.sp,
                                    color = if (isMe && !isKilat) MaterialTheme.colorScheme.onPrimary.copy(alpha = 0.7f)
                                    else MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                    }
                }
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(8.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text("Tulis pesan...") },
                    modifier = Modifier.weight(1f),
                    maxLines = 4
                )
                Spacer(Modifier.width(8.dp))
                IconButton(
                    onClick = {
                        val clean = draft.trim()
                        if (clean.isNotEmpty()) {
                            draft = ""
                            onSendText(clean)
                        }
                    }
                ) {
                    Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Kirim")
                }
            }
        }
    }
}

@Composable
private fun KilatTogetherDialog(
    onDismiss: () -> Unit,
    onSendToken: (String) -> Unit
) {
    var bucketText by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Kilat Together") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { onSendToken("[KILAT:PING]") },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Kirim Gentle Ping (Thinking of you)") }

                Button(
                    onClick = {
                        val exp = System.currentTimeMillis() + 6L * 3_600_000L
                        onSendToken("[KILAT:MOOD|heart.fill|Kangen|$exp]")
                    },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Mood: Kangen") }

                Button(
                    onClick = { onSendToken("[KILAT:SNAP_REQ]") },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Minta Live Snap") }

                OutlinedTextField(
                    value = bucketText,
                    onValueChange = { bucketText = it },
                    label = { Text("Tambah Bucket List") },
                    singleLine = true
                )
                Button(
                    onClick = {
                        val clean = bucketText.trim().replace("|", " ")
                        if (clean.isNotEmpty()) {
                            val id = UUID.randomUUID().toString().take(8)
                            onSendToken("[KILAT:BUCKET|ADD|$id|$clean]")
                        }
                    },
                    enabled = bucketText.isNotBlank(),
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Kirim ke Bucket List") }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Tutup") } }
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun VaultScreen(items: List<VaultItem>, onBack: () -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Kembali")
                    }
                },
                title = { Text("Safe Vault") }
            )
        }
    ) { pad ->
        if (items.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(pad), contentAlignment = Alignment.Center) {
                Text("Belum ada item di Safe Vault.")
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize().padding(pad).padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                items(items) { it ->
                    Surface(tonalElevation = 2.dp, shape = RoundedCornerShape(10.dp), modifier = Modifier.fillMaxWidth()) {
                        Column(Modifier.padding(12.dp)) {
                            Text("${it.chatTitle} · ${it.tag}", fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                            Text(
                                it.originalText.ifBlank { it.currentText },
                                style = MaterialTheme.typography.bodySmall
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun friendlyPreview(raw: String): String {
    val t = raw.trim()
    if (!t.startsWith("[KILAT:") || !t.endsWith("]")) return raw
    val parts = t.removePrefix("[KILAT:").removeSuffix("]").split("|")
    return when (parts.firstOrNull()) {
        "MOOD" -> "Mood: ${parts.getOrElse(2) { "Aktif" }}"
        "EVENT" -> "Tanggal: ${parts.getOrElse(1) { "Momen" }} (${parts.getOrElse(2) { "" }})"
        "BUCKET" -> if (parts.getOrNull(1) == "ADD") "Bucket List: ${parts.getOrElse(3) { "" }}" else "Bucket List diperbarui"
        "PING" -> "Thinking of you"
        "SNAP_REQ" -> "Permintaan Live Snap"
        else -> "Kilat Sync"
    }
}

private fun formatTime(epochMs: Long): String {
    if (epochMs <= 0L) return ""
    return SimpleDateFormat("HH:mm", Locale.getDefault()).format(Date(epochMs))
}

private fun renderQrBitmap(payload: String, size: Int): Bitmap? = runCatching {
    val matrix = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, size, size)
    val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.RGB_565)
    for (x in 0 until size) {
        for (y in 0 until size) {
            bmp.setPixel(x, y, if (matrix[x, y]) android.graphics.Color.BLACK else android.graphics.Color.WHITE)
        }
    }
    bmp
}.getOrNull()
