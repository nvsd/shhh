// shhh-gm is Shhh's helper for Google Messages (which also carries Google Fi texts).
//
// It embeds libgm from mautrix-gmessages and speaks newline-delimited JSON on stdin/stdout;
// stderr is for logs. It keeps nothing on disk: Shhh hands it the session at start and saves
// every new session the helper reports, so the OS keychain is the only place a secret lives.
//
// Requests:  {"id": 1, "method": "send", "params": {...}}
// Replies:   {"id": 1, "result": {...}}  or  {"id": 1, "error": "..."}
// Events:    {"event": "message", "data": {...}}
//
// libgm is AGPL-3.0, so this helper is too; it runs as a separate process from Shhh.
package main

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"
	"sync"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/util/exhttp"

	"go.mau.fi/mautrix-gmessages/pkg/libgm"
	"go.mau.fi/mautrix-gmessages/pkg/libgm/events"
	"go.mau.fi/mautrix-gmessages/pkg/libgm/gmproto"
	"go.mau.fi/mautrix-gmessages/pkg/libgm/util"
)

type request struct {
	ID     int64           `json:"id"`
	Method string          `json:"method"`
	Params json.RawMessage `json:"params"`
}

type helper struct {
	out    *json.Encoder
	outMu  sync.Mutex
	log    zerolog.Logger
	ctx    context.Context
	client *libgm.Client

	mu    sync.Mutex
	convs map[string]*gmproto.Conversation

	// Pairing in progress.
	pairAuth *libgm.AuthData
	pairSess *libgm.PairingSession

	// Connection state. libgm never sends ClientReady: the session is usable once Google
	// sends a BROWSER_ACTIVE alert, and that is when the conversation list is fetched.
	fullSync  bool
	ready     bool
	syncedAny bool
	syncing   sync.Mutex
	sims      []*gmproto.SIMCard
}

func main() {
	log := zerolog.New(zerolog.ConsoleWriter{Out: os.Stderr, NoColor: true}).With().Timestamp().Logger()
	if os.Getenv("SHHH_GM_DEBUG") == "" {
		log = log.Level(zerolog.InfoLevel)
	}
	h := &helper{
		out:   json.NewEncoder(os.Stdout),
		log:   log,
		ctx:   context.Background(),
		convs: map[string]*gmproto.Conversation{},
	}
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 1024*1024), 64*1024*1024)
	h.emit("hello", map[string]any{"version": 1})
	var inflight sync.WaitGroup
	for in.Scan() {
		var req request
		if err := json.Unmarshal(in.Bytes(), &req); err != nil {
			h.log.Warn().Err(err).Msg("bad request line")
			continue
		}
		inflight.Add(1)
		go func() {
			defer inflight.Done()
			h.handle(req)
		}()
	}
	inflight.Wait()
	// Stdin closed: Shhh quit or restarted us.
	if h.client != nil {
		h.client.Disconnect()
	}
}

func (h *helper) write(v any) {
	h.outMu.Lock()
	defer h.outMu.Unlock()
	if err := h.out.Encode(v); err != nil {
		os.Exit(1)
	}
}

func (h *helper) emit(event string, data any) {
	h.write(map[string]any{"event": event, "data": data})
}

func (h *helper) reply(id int64, result any, err error) {
	if err != nil {
		h.write(map[string]any{"id": id, "error": err.Error()})
		return
	}
	if result == nil {
		result = map[string]any{}
	}
	h.write(map[string]any{"id": id, "result": result})
}

func (h *helper) handle(req request) {
	ctx, cancel := context.WithTimeout(h.ctx, 5*time.Minute)
	defer cancel()
	defer func() {
		if p := recover(); p != nil {
			h.reply(req.ID, nil, fmt.Errorf("%v", p))
		}
	}()
	var result any
	var err error
	switch req.Method {
	case "start":
		result, err = h.start(ctx, req.Params)
	case "login.start":
		result, err = h.loginStart(ctx, req.Params)
	case "login.wait":
		result, err = h.loginWait(ctx)
	case "login.cancel":
		if h.client != nil && h.pairSess != nil {
			_ = h.client.CancelGaiaPairing(ctx, h.pairSess)
		}
	case "send":
		result, err = h.send(ctx, req.Params)
	case "mark_read":
		var p struct {
			ConversationID string `json:"conversation_id"`
			MessageID      string `json:"message_id"`
		}
		if err = json.Unmarshal(req.Params, &p); err == nil {
			err = h.need().MarkRead(ctx, p.ConversationID, p.MessageID)
		}
	case "act":
		err = h.act(ctx, req.Params)
	case "backfill":
		result, err = h.backfill(ctx, req.Params)
	case "media":
		result, err = h.media(ctx, req.Params)
	case "logout":
		if h.client != nil {
			err = h.client.UnpairGaia(ctx)
		}
	default:
		err = fmt.Errorf("unknown method %q", req.Method)
	}
	h.reply(req.ID, result, err)
}

func (h *helper) need() *libgm.Client {
	if h.client == nil {
		panic("not started")
	}
	return h.client
}

func (h *helper) newClient(ad *libgm.AuthData) *libgm.Client {
	c := libgm.NewClient(ad, nil, h.log.With().Str("component", "libgm").Logger(), exhttp.ClientSettings{})
	c.BrowserDetails = &gmproto.BrowserDetails{
		UserAgent:   util.UserAgent,
		BrowserType: util.BrowserDetailsMessage.BrowserType,
		OS:          "Shhh",
		DeviceType:  util.BrowserDetailsMessage.DeviceType,
	}
	return c
}

func (h *helper) saveSession() {
	if h.client == nil || h.client.AuthData == nil {
		return
	}
	raw, err := json.Marshal(h.client.AuthData)
	if err != nil {
		h.log.Err(err).Msg("couldn't encode session")
		return
	}
	h.emit("session", json.RawMessage(raw))
}

// start connects with a saved session.
func (h *helper) start(ctx context.Context, params json.RawMessage) (any, error) {
	var p struct {
		Session  json.RawMessage `json:"session"`
		FullSync bool            `json:"full_sync"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, err
	}
	ad := libgm.NewAuthData()
	if err := json.Unmarshal(p.Session, ad); err != nil {
		return nil, fmt.Errorf("bad session: %w", err)
	}
	if ad.TachyonAuthToken == nil || !ad.HasCookies() {
		h.emit("status", map[string]any{"state": "logged_out", "detail": "Pair with your phone again"})
		return nil, errors.New("not paired")
	}
	h.fullSync = p.FullSync
	h.client = h.newClient(ad)
	h.client.SetEventHandler(h.onEvent)
	h.emit("status", map[string]any{"state": "connecting"})
	if err := h.client.FetchConfig(ctx); err != nil {
		h.log.Warn().Err(err).Msg("fetching config failed")
	} else if h.client.Config.GetDeviceInfo().GetEmail() == "" {
		h.emit("status", map[string]any{"state": "logged_out", "detail": "Google signed this device out"})
		return nil, errors.New("signed out")
	}
	if err := h.client.Connect(h.ctx); err != nil {
		if isAuthError(err) {
			h.emit("status", map[string]any{"state": "logged_out", "detail": "Google signed this device out"})
		}
		return nil, err
	}
	go h.syncIfStillEmpty()
	return map[string]any{"email": h.client.Config.GetDeviceInfo().GetEmail()}, nil
}

func isAuthError(err error) bool {
	return errors.Is(err, events.ErrRequestedEntityNotFound) || strings.Contains(err.Error(), "401") ||
		strings.Contains(err.Error(), "invalid authentication")
}

// loginStart begins Google-account pairing with the cookies from the sign-in window.
func (h *helper) loginStart(ctx context.Context, params json.RawMessage) (any, error) {
	var p struct {
		Cookies  map[string]string `json:"cookies"`
		BotGuard string            `json:"botguard"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, err
	}
	token, err := libgm.ParseBotGuardToken(p.BotGuard)
	if err != nil {
		return nil, err
	}
	ad := h.pairAuth
	if ad == nil {
		ad = libgm.NewAuthData()
		ad.SetCookies(p.Cookies)
	}
	if token == nil {
		// Google asks most sign-ins for a BotGuard attestation made in the sign-in window.
		h.pairAuth = ad
		return map[string]any{
			"step":       "botguard",
			"url":        "https://messages.google.com/web/config",
			"extract_js": libgm.BotGuardExtractJS,
		}, nil
	}
	h.client = h.newClient(ad)
	h.client.SetEventHandler(func(evt any) {})
	if err := h.client.FetchConfig(ctx); err != nil {
		return nil, fmt.Errorf("couldn't reach Google Messages: %w", err)
	}
	emoji, sess, err := h.client.StartGaiaPairing(ctx, h.ctx, token)
	if err != nil {
		h.client.Disconnect()
		switch {
		case errors.Is(err, libgm.ErrNoDevicesFound):
			return nil, errors.New("no phone with Google Messages is signed in to this Google account")
		case errors.Is(err, libgm.ErrPhoneNotFound), errors.Is(err, libgm.ErrPhoneInactive):
			return nil, errors.New("your phone didn't answer; open Google Messages on it and try again")
		case errors.Is(err, events.ErrAttestationRequired):
			return nil, errors.New("Google wants another sign-in check; try again")
		}
		return nil, err
	}
	h.pairSess = sess
	return map[string]any{"step": "emoji", "emoji": emoji}, nil
}

// loginWait waits for the person to tap the emoji on the phone.
func (h *helper) loginWait(ctx context.Context) (any, error) {
	if h.client == nil || h.pairSess == nil {
		return nil, errors.New("no pairing in progress")
	}
	_, err := h.client.FinishGaiaPairing(ctx, h.pairSess)
	h.pairSess, h.pairAuth = nil, nil
	if err != nil {
		h.client.Disconnect()
		switch {
		case errors.Is(err, libgm.ErrIncorrectEmoji):
			return nil, errors.New("that wasn't the matching emoji; try again")
		case errors.Is(err, libgm.ErrPairingCancelled):
			return nil, errors.New("cancelled on the phone")
		case errors.Is(err, libgm.ErrPairingTimeout):
			return nil, errors.New("the phone didn't confirm in time")
		}
		return nil, err
	}
	email := h.client.AuthData.Mobile.GetSourceID()
	h.saveSession()
	h.client.Disconnect()
	return map[string]any{"email": email}, nil
}

func (h *helper) onEvent(evt any) {
	switch e := evt.(type) {
	case *events.ClientReady:
		// Older libgm sent this; the current one doesn't. Kept so either works.
		for _, c := range e.Conversations {
			h.conversation(c)
		}
		h.becameActive()
	case *gmproto.UserAlertEvent:
		h.alert(e.GetAlertType())
	case *events.HackySetActiveMayFail:
		go h.retryActive()
	case *gmproto.Settings:
		h.mu.Lock()
		h.sims = e.GetSIMCards()
		h.mu.Unlock()
		var sims []map[string]any
		for _, c := range e.GetSIMCards() {
			sims = append(sims, map[string]any{
				"carrier": c.GetSIMData().GetCarrierName(),
				"number":  c.GetSIMData().GetFormattedPhoneNumber(),
			})
		}
		h.emit("settings", map[string]any{"sims": sims})
	case *events.AuthTokenRefreshed:
		h.saveSession()
	case *gmproto.Conversation:
		h.conversation(e)
	case *libgm.WrappedMessage:
		h.message(e.Message, e.IsOld)
	case *gmproto.TypingData:
		if e.GetType() == gmproto.TypingTypes_STARTED_TYPING {
			h.emit("typing", map[string]any{
				"conversation_id": e.GetConversationID(),
				"participant_id":  e.GetUser().GetNumber(),
			})
		}
	case *events.PhoneNotResponding:
		h.emit("status", map[string]any{"state": "phone_offline", "detail": "Phone offline"})
	case *events.PhoneRespondingAgain, *events.ListenRecovered:
		// Live only once Google has made this the active session; before that the
		// connection is up but nothing can be read.
		if h.isReady() {
			h.emit("status", map[string]any{"state": "live"})
		} else {
			h.emit("status", map[string]any{"state": "connecting"})
		}
	case *events.ListenTemporaryError:
		h.emit("status", map[string]any{"state": "degraded", "detail": e.Error.Error()})
	case *events.ListenFatalError:
		state := "error"
		if isAuthError(e.Error) {
			state = "logged_out"
		}
		h.emit("status", map[string]any{"state": state, "detail": e.Error.Error()})
	case *events.GaiaLoggedOut, *gmproto.RevokePairData:
		h.emit("status", map[string]any{"state": "logged_out", "detail": "Google signed this device out"})
	case *events.NoDataReceived:
		// The client reconnects by itself; only a failure after that is worth showing.
		h.emit("status", map[string]any{"state": "connecting"})
	}
}

// becameActive runs when Google says this session is the active one: say so, and fetch the
// conversation list (with recent messages on the first run after pairing).
func (h *helper) becameActive() {
	h.mu.Lock()
	h.ready = true
	full := h.fullSync
	h.fullSync = false
	h.mu.Unlock()
	h.emit("status", map[string]any{"state": "live"})
	h.saveSession()
	go h.sync(full)
}

func (h *helper) alert(t gmproto.AlertType) {
	switch t {
	case gmproto.AlertType_BROWSER_ACTIVE:
		h.becameActive()
	case gmproto.AlertType_BROWSER_INACTIVE:
		h.mu.Lock()
		h.ready = false
		h.mu.Unlock()
		h.emit("status", map[string]any{"state": "degraded", "detail": "Google Messages is open in another browser"})
	case gmproto.AlertType_BROWSER_INACTIVE_FROM_TIMEOUT, gmproto.AlertType_BROWSER_INACTIVE_FROM_INACTIVITY:
		h.mu.Lock()
		h.ready = false
		h.mu.Unlock()
		h.emit("status", map[string]any{"state": "connecting"})
		go func() {
			time.Sleep(2 * time.Second)
			if err := h.client.SetActiveSession(h.ctx); err != nil {
				h.log.Warn().Err(err).Msg("re-activating the session failed")
			}
		}()
	case gmproto.AlertType_MOBILE_DATABASE_SYNC_COMPLETE:
		go h.sync(false)
	}
}

func (h *helper) isReady() bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.ready
}

// retryActive is what mautrix-gmessages does when the phone was slow to answer at connect:
// ask to be the active session again, then sync anyway.
func (h *helper) retryActive() {
	time.Sleep(7 * time.Second)
	if h.isReady() {
		return
	}
	h.log.Warn().Msg("not active yet; asking again")
	if err := h.client.SetActiveSession(h.ctx); err != nil {
		h.log.Warn().Err(err).Msg("re-activating the session failed")
	}
}

// syncIfStillEmpty fetches the conversation list even if Google never says the session is
// active, so a slow phone can't leave the list empty.
func (h *helper) syncIfStillEmpty() {
	time.Sleep(20 * time.Second)
	h.mu.Lock()
	done := h.syncedAny
	full := h.fullSync
	h.fullSync = false
	h.mu.Unlock()
	if !done {
		h.log.Warn().Msg("no active-session signal yet; fetching conversations anyway")
		h.sync(full)
	}
}

// sync lists recent conversations. A full sync (first run after pairing) also fetches the
// last 25 messages of the 40 newest; a light one fetches the last 10 of the 10 newest, which
// catches what arrived while Shhh was closed.
func (h *helper) sync(full bool) {
	h.syncing.Lock()
	defer h.syncing.Unlock()
	count, deep, per := int64(25), 10, int64(10)
	if full {
		count, deep, per = 75, 40, 25
	}
	var resp *gmproto.ListConversationsResponse
	var err error
	for attempt := 0; attempt < 3; attempt++ {
		resp, err = h.client.ListConversations(h.ctx, &gmproto.ListConversationsRequest{
			Count: count, Folder: gmproto.ListConversationsRequest_INBOX,
		})
		if err == nil {
			break
		}
		h.log.Warn().Err(err).Int("attempt", attempt+1).Msg("listing conversations failed")
		time.Sleep(time.Duration(5*(attempt+1)) * time.Second)
	}
	if err != nil {
		h.emit("status", map[string]any{"state": "degraded", "detail": "Couldn't load your texts; is your phone online?"})
		return
	}
	convs := resp.GetConversations()
	h.log.Info().Int("count", len(convs)).Bool("full", full).Msg("syncing conversations")
	h.mu.Lock()
	h.syncedAny = true
	h.mu.Unlock()
	// The phone answered, so texts are flowing even if Google never sent BROWSER_ACTIVE.
	h.emit("status", map[string]any{"state": "live"})
	for _, c := range convs {
		h.conversation(c)
	}
	for i, c := range convs {
		if i >= deep {
			break
		}
		resp, err := h.client.FetchMessages(h.ctx, c.GetConversationID(), per, nil)
		if err != nil {
			h.log.Warn().Err(err).Str("conversation", c.GetConversationID()).Msg("fetching messages failed")
			continue
		}
		for _, m := range resp.GetMessages() {
			h.message(m, true)
		}
		time.Sleep(150 * time.Millisecond)
	}
	if full {
		h.emit("synced", map[string]any{})
	}
}

type participant struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Number string `json:"number,omitempty"`
	IsMe   bool   `json:"is_me"`
}

func (h *helper) conversation(c *gmproto.Conversation) {
	h.mu.Lock()
	h.convs[c.GetConversationID()] = c
	h.mu.Unlock()
	var people []participant
	for _, p := range c.GetParticipants() {
		people = append(people, participant{
			ID:     p.GetID().GetParticipantID(),
			Name:   p.GetFullName(),
			Number: p.GetFormattedNumber(),
			IsMe:   p.GetIsMe(),
		})
	}
	sim := c.GetSimCard().GetSIMData()
	if sim.GetCarrierName() == "" {
		// Some conversations carry no SIM; with one SIM on the phone, it's that one.
		h.mu.Lock()
		if len(h.sims) == 1 {
			sim = h.sims[0].GetSIMData()
		}
		h.mu.Unlock()
	}
	h.emit("conversation", map[string]any{
		"id":           c.GetConversationID(),
		"name":         c.GetName(),
		"is_group":     c.GetIsGroupChat(),
		"unread":       c.GetUnread(),
		"pinned":       c.GetPinned(),
		"last_ts":      c.GetLastMessageTimestamp(),
		"status":       c.GetStatus().String(),
		"participants": people,
		"carrier":      sim.GetCarrierName(),
		"sim_number":   sim.GetFormattedPhoneNumber(),
	})
}

type media struct {
	ID   string `json:"id"`
	Name string `json:"name"`
	Mime string `json:"mime"`
	Size int64  `json:"size"`
	// Hex decryption key: the "media" method needs it to fetch the bytes.
	Key string `json:"key,omitempty"`
}

func (h *helper) message(m *gmproto.Message, old bool) {
	if m == nil {
		return
	}
	var text []string
	var files []media
	for _, info := range m.GetMessageInfo() {
		if mc := info.GetMessageContent(); mc != nil && mc.GetContent() != "" {
			text = append(text, mc.GetContent())
		}
		if md := info.GetMediaContent(); md != nil {
			files = append(files, media{ID: md.GetMediaID(), Name: md.GetMediaName(), Mime: md.GetMimeType(), Size: md.GetSize(), Key: hex.EncodeToString(md.GetDecryptionKey())})
		}
	}
	status := m.GetMessageStatus().GetStatus().String()
	fromMe := m.GetSenderParticipant().GetIsMe() || strings.HasPrefix(status, "OUTGOING")
	reactions := map[string][]string{}
	for _, r := range m.GetReactions() {
		emoji := r.GetData().GetUnicode()
		if emoji != "" {
			reactions[emoji] = append(reactions[emoji], r.GetParticipantIDs()...)
		}
	}
	h.emit("message", map[string]any{
		"id":              m.GetMessageID(),
		"conversation_id": m.GetConversationID(),
		"from_me":         fromMe,
		"sender_id":       m.GetParticipantID(),
		"sender_name":     m.GetSenderParticipant().GetFullName(),
		"sender_number":   m.GetSenderParticipant().GetFormattedNumber(),
		"ts":              m.GetTimestamp(),
		"text":            strings.Join(text, "\n"),
		"media":           files,
		"status":          status,
		"tmp_id":          m.GetTmpID(),
		"reply_to":        m.GetReplyMessage().GetMessageID(),
		"reactions":       reactions,
		"old":             old,
	})
}

func (h *helper) send(ctx context.Context, params json.RawMessage) (any, error) {
	var p struct {
		ConversationID string `json:"conversation_id"`
		Text           string `json:"text"`
		TmpID          string `json:"tmp_id"`
		ReplyTo        string `json:"reply_to"`
		// Phone numbers for a conversation that doesn't exist yet (a new text from Shhh).
		To []string `json:"to"`
		// Local files to send with it, each its own message part.
		Files []struct {
			Path string `json:"path"`
			Name string `json:"name"`
			Mime string `json:"mime"`
		} `json:"files"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, err
	}
	c := h.need()
	var conv *gmproto.Conversation
	if len(p.To) > 0 {
		var err error
		if conv, err = h.startConversation(ctx, p.To); err != nil {
			return nil, err
		}
		p.ConversationID = conv.GetConversationID()
	}
	h.mu.Lock()
	if conv == nil {
		conv = h.convs[p.ConversationID]
	}
	h.mu.Unlock()
	if conv == nil {
		var err error
		if conv, err = c.GetConversation(ctx, p.ConversationID); err != nil {
			return nil, fmt.Errorf("unknown conversation: %w", err)
		}
	}
	tmp := "tmp_" + p.TmpID
	req := &gmproto.SendMessageRequest{
		ConversationID: p.ConversationID,
		MessagePayload: &gmproto.MessagePayload{
			TmpID:          tmp,
			ConversationID: p.ConversationID,
			ParticipantID:  conv.GetDefaultOutgoingID(),
			TmpID2:         tmp,
		},
		SIMPayload: conv.GetSimCard().GetSIMData().GetSIMPayload(),
		TmpID:      tmp,
	}
	for _, f := range p.Files {
		data, err := os.ReadFile(f.Path)
		if err != nil {
			return nil, fmt.Errorf("couldn't read %s: %w", f.Name, err)
		}
		media, err := c.UploadMedia(ctx, data, f.Name, f.Mime)
		if err != nil {
			return nil, fmt.Errorf("couldn't upload %s: %w", f.Name, err)
		}
		req.MessagePayload.MessageInfo = append(req.MessagePayload.MessageInfo, &gmproto.MessageInfo{
			Data: &gmproto.MessageInfo_MediaContent{MediaContent: media},
		})
	}
	if p.Text != "" || len(req.MessagePayload.MessageInfo) == 0 {
		req.MessagePayload.MessageInfo = append(req.MessagePayload.MessageInfo, &gmproto.MessageInfo{
			Data: &gmproto.MessageInfo_MessageContent{MessageContent: &gmproto.MessageContent{Content: p.Text}},
		})
	}
	if p.ReplyTo != "" {
		req.Reply = &gmproto.ReplyPayload{MessageID: p.ReplyTo}
	}
	resp, err := c.SendMessage(ctx, req)
	if err != nil {
		return nil, err
	}
	if resp.GetStatus() != gmproto.SendMessageResponse_SUCCESS {
		return nil, fmt.Errorf("Google Messages refused the send (%s)", resp.GetStatus().String())
	}
	return map[string]any{"tmp_id": tmp, "conversation_id": p.ConversationID}, nil
}

// act does something to a conversation or message other than sending: react, unreact,
// delete a message, mute, unmute, mark unread.
func (h *helper) act(ctx context.Context, params json.RawMessage) error {
	var p struct {
		ConversationID string `json:"conversation_id"`
		Action         string `json:"action"`
		MessageID      string `json:"message_id"`
		Emoji          string `json:"emoji"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return err
	}
	c := h.need()
	h.mu.Lock()
	conv := h.convs[p.ConversationID]
	h.mu.Unlock()
	refused := errors.New("Google Messages on the phone refused it")
	switch p.Action {
	case "react", "unreact":
		action := gmproto.SendReactionRequest_ADD
		if p.Action == "unreact" {
			action = gmproto.SendReactionRequest_REMOVE
		}
		resp, err := c.SendReaction(ctx, &gmproto.SendReactionRequest{
			MessageID:    p.MessageID,
			ReactionData: gmproto.MakeReactionData(p.Emoji),
			Action:       action,
			SIMPayload:   conv.GetSimCard().GetSIMData().GetSIMPayload(),
		})
		if err != nil {
			return err
		} else if !resp.GetSuccess() {
			return refused
		}
	case "delete":
		resp, err := c.DeleteMessage(ctx, p.MessageID)
		if err != nil {
			return err
		} else if !resp.GetSuccess() {
			return refused
		}
	case "mute", "unmute", "mark_unread":
		status := map[string]gmproto.ConversationActionStatus{
			"mute":        gmproto.ConversationActionStatus_MUTE_CONVERSATION,
			"unmute":      gmproto.ConversationActionStatus_UNMUTE_CONVERSATION,
			"mark_unread": gmproto.ConversationActionStatus_MARK_UNREAD,
		}[p.Action]
		resp, err := c.UpdateConversation(ctx, &gmproto.UpdateConversationRequest{
			Action:         status,
			ConversationID: p.ConversationID,
			Data: &gmproto.UpdateConversationRequest_DeleteData{DeleteData: &gmproto.DeleteConversationData{
				ConversationID: p.ConversationID,
			}},
		})
		if err != nil {
			return err
		} else if !resp.GetSuccess() {
			return refused
		}
	default:
		return fmt.Errorf("unsupported: %s", p.Action)
	}
	return nil
}

// startConversation finds or creates the conversation with these numbers, and reports it
// so Shhh has the thread before the first message's echo arrives.
func (h *helper) startConversation(ctx context.Context, numbers []string) (*gmproto.Conversation, error) {
	req := &gmproto.GetOrCreateConversationRequest{}
	for _, n := range numbers {
		req.Numbers = append(req.Numbers, &gmproto.ContactNumber{MysteriousInt: 2, Number: n, Number2: n})
	}
	c := h.need()
	resp, err := c.GetOrCreateConversation(ctx, req)
	if err == nil && resp.GetStatus() == gmproto.GetOrCreateConversationResponse_CREATE_RCS {
		yes, name := true, ""
		req.CreateRCSGroup, req.RCSGroupName = &yes, &name
		resp, err = c.GetOrCreateConversation(ctx, req)
	}
	if err != nil {
		return nil, fmt.Errorf("couldn't start the conversation: %w", err)
	}
	conv := resp.GetConversation()
	if conv.GetConversationID() == "" {
		return nil, fmt.Errorf("Google Messages didn't start the conversation (%s)", resp.GetStatus().String())
	}
	h.conversation(conv)
	return conv, nil
}

// media downloads and decrypts one attachment, returned as base64.
func (h *helper) media(ctx context.Context, params json.RawMessage) (any, error) {
	var p struct {
		ID  string `json:"id"`
		Key string `json:"key"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, err
	}
	key, err := hex.DecodeString(p.Key)
	if err != nil {
		return nil, err
	}
	r, err := h.need().DownloadMedia(ctx, p.ID, key)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	data, err := io.ReadAll(r)
	if err != nil {
		return nil, err
	}
	return map[string]any{"data": base64.StdEncoding.EncodeToString(data)}, nil
}

func (h *helper) backfill(ctx context.Context, params json.RawMessage) (any, error) {
	var p struct {
		ConversationID string `json:"conversation_id"`
		Count          int64  `json:"count"`
		BeforeTS       int64  `json:"before_ts"`
		BeforeID       string `json:"before_id"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, err
	}
	var cursor *gmproto.Cursor
	if p.BeforeID != "" {
		cursor = &gmproto.Cursor{LastItemID: p.BeforeID, LastItemTimestamp: p.BeforeTS}
	}
	resp, err := h.need().FetchMessages(ctx, p.ConversationID, p.Count, cursor)
	if err != nil {
		return nil, err
	}
	for _, m := range resp.GetMessages() {
		h.message(m, true)
	}
	return map[string]any{"count": len(resp.GetMessages()), "more": resp.GetCursor() != nil}, nil
}
