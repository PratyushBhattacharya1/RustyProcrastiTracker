using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using Accessibility;

public static class Ui
{
    public const uint Command = 0x0111;
    public const uint Click = 0x00F5;

    public const uint SetText = 0x000C;
    public const uint QueryEndSession = 0x0011;
    public const uint Away = 0x8001;
    public const uint ComboSelect = 0x014E;

    private delegate bool VisitWindow(IntPtr window, IntPtr arg);

    [StructLayout(LayoutKind.Sequential)]
    private struct Point { public int X, Y; }

    [StructLayout(LayoutKind.Sequential)]
    private struct Rect { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct GuiThreadInfo
    {
        public int Size, Flags;
        public IntPtr Active, Focus, Capture, MenuOwner, MoveSize, Caret;
        public Rect CaretRect;
    }

    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] private static extern bool GetGUIThreadInfo(uint thread, ref GuiThreadInfo info);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] private static extern bool MoveWindow(IntPtr window, int x, int y, int width, int height, bool repaint);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongW")] private static extern int GetWindowLong(IntPtr window, int index);
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] private static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] private static extern int GetDlgCtrlID(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr window, int id);
    [DllImport("user32.dll")] private static extern bool EnumWindows(VisitWindow visit, IntPtr arg);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr window, VisitWindow visit, IntPtr arg);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out int pid);
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint from, uint to, bool attach);
    [DllImport("user32.dll")] private static extern bool ScreenToClient(IntPtr window, ref Point point);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", SetLastError = true)] private static extern bool PostMessage(IntPtr window, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr SendMessageTimeout(IntPtr window, uint msg, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
    [DllImport("oleacc.dll")]
    private static extern int AccessibleObjectFromWindow(IntPtr window, uint id, ref Guid iid, [MarshalAs(UnmanagedType.Interface)] out IAccessible accessible);
    [DllImport("oleacc.dll")]
    private static extern int AccessibleChildren(IAccessible parent, int start, int count, [Out, MarshalAs(UnmanagedType.LPArray, SizeParamIndex = 2)] object[] children, out int fetched);

    public static IntPtr Find(int pid, string windowClass, string title)
    {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr window, IntPtr unused) {
            int owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != pid) return true;
            var text = new StringBuilder(256);
            GetClassName(window, text, text.Capacity);
            if (text.ToString() != windowClass) return true;
            if (!String.IsNullOrEmpty(title)) {
                if (!IsWindowVisible(window)) return true;
                text.Clear();
                GetWindowText(window, text, text.Capacity);
                if (text.ToString() != title) return true;
            }
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    private static string ClassName(IntPtr window)
    {
        var name = new StringBuilder(256);
        GetClassName(window, name, name.Capacity);
        return name.ToString();
    }

    private static IEnumerable<IntPtr> Descendants(IntPtr window)
    {
        var children = new List<IntPtr>();
        EnumChildWindows(window, delegate(IntPtr child, IntPtr unused) {
            children.Add(child);
            return true;
        }, IntPtr.Zero);
        return children;
    }

    public static IntPtr FileNameEdit(IntPtr dialog)
    {
        // The shell nests the filename edit under the combo or in a DirectUI pane.
        foreach (var child in Descendants(dialog)) {
            int id = GetDlgCtrlID(child);
            if ((id == 0x3E9 || id == 0x480 || id == 0x47C) && ClassName(child) == "Edit" &&
                IsWindowVisible(child)) return child;
        }
        return IntPtr.Zero;
    }

    public static string ControlTypes(IntPtr dialog)
    {
        // Diagnostic for differing Windows dialog layouts. Omit window text and paths.
        var controls = new List<string>();
        foreach (var child in Descendants(dialog))
            if (IsWindowVisible(child)) controls.Add(ClassName(child) + ":0x" + GetDlgCtrlID(child).ToString("X"));
        return String.Join(", ", controls);
    }

    public static void Activate(IntPtr window)
    {
        if (SetForegroundWindow(window)) return;
        int owner;
        uint foreground = GetWindowThreadProcessId(GetForegroundWindow(), out owner);
        uint current = GetCurrentThreadId();
        if (foreground == 0 || foreground == current || !AttachThreadInput(current, foreground, true)) return;
        try { SetForegroundWindow(window); }
        finally { AttachThreadInput(current, foreground, false); }
    }

    // Types into whatever has the focus, with the Windows key held if asked.
    public static void PressKey(byte key, bool windowsKey)
    {
        const byte LeftWindows = 0x5B;
        const uint Extended = 1, Up = 2;
        if (windowsKey) keybd_event(LeftWindows, 0, Extended, UIntPtr.Zero);
        keybd_event(key, 0, 0, UIntPtr.Zero);
        keybd_event(key, 0, Up, UIntPtr.Zero);
        if (windowsKey) keybd_event(LeftWindows, 0, Extended | Up, UIntPtr.Zero);
    }

    public static int ProcessId(IntPtr window)
    {
        int owner;
        GetWindowThreadProcessId(window, out owner);
        return owner;
    }

    // Whether a control that can use the keyboard has the focus of the window's thread.
    public static bool HasKeyboardFocus(IntPtr window)
    {
        int owner;
        var info = new GuiThreadInfo { Size = Marshal.SizeOf(typeof(GuiThreadInfo)) };
        return GetGUIThreadInfo(GetWindowThreadProcessId(window, out owner), ref info) &&
            info.Focus != IntPtr.Zero && IsWindowVisible(info.Focus) && IsWindowEnabled(info.Focus);
    }

    // The width and the height, frame included.
    public static int[] WindowSize(IntPtr window)
    {
        Rect rect;
        if (!GetWindowRect(window, out rect)) throw new Win32Exception();
        return new[] { rect.Right - rect.Left, rect.Bottom - rect.Top };
    }

    public static void Resize(IntPtr window, int width, int height)
    {
        Rect rect;
        if (!GetWindowRect(window, out rect)) throw new Win32Exception();
        if (!MoveWindow(window, rect.Left, rect.Top, width, height, true)) throw new Win32Exception();
    }

    public static bool HasStyle(IntPtr window, int style)
    {
        return (GetWindowLong(window, -16) & style) == style; // GWL_STYLE
    }

    // The ids of the controls that the window cuts off or that overlap one before them.
    public static string Misplaced(IntPtr window, int[] ids)
    {
        Rect client;
        if (!GetClientRect(window, out client)) throw new Win32Exception();
        var origin = new Point();
        ScreenToClient(window, ref origin);
        var placed = new List<Rect>();
        var misplaced = new List<string>();
        foreach (int id in ids) {
            Rect r;
            if (!GetWindowRect(GetDlgItem(window, id), out r)) throw new Win32Exception();
            r.Left += origin.X; r.Right += origin.X; r.Top += origin.Y; r.Bottom += origin.Y;
            bool fits = r.Left >= 0 && r.Top >= 0 && r.Left < r.Right && r.Top < r.Bottom &&
                r.Right <= client.Right && r.Bottom <= client.Bottom;
            foreach (var other in placed)
                if (r.Left < other.Right && other.Left < r.Right && r.Top < other.Bottom && other.Top < r.Bottom)
                    fits = false;
            placed.Add(r);
            if (!fits) misplaced.Add(id.ToString());
        }
        return String.Join(", ", misplaced);
    }

    public static int ClientWidth(IntPtr window)
    {
        Rect rect;
        if (!GetClientRect(window, out rect)) throw new Win32Exception();
        return rect.Right;
    }

    public static void Post(IntPtr window, uint msg, int w, IntPtr l)
    {
        if (!PostMessage(window, msg, new IntPtr(w), l)) throw new Win32Exception();
    }

    public static IntPtr Send(IntPtr window, uint msg, int w, IntPtr l)
    {
        IntPtr result;
        // SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT
        if (SendMessageTimeout(window, msg, new IntPtr(w), l, 0x22, 3000, out result) == IntPtr.Zero)
            throw new InvalidOperationException("Window message did not complete: 0x" + msg.ToString("X"));
        return result;
    }

    public static void Text(IntPtr window, string text)
    {
        IntPtr input = Marshal.StringToHGlobalUni(text);
        try { Send(window, SetText, 0, input); }
        finally { Marshal.FreeHGlobal(input); }
    }

    public static void TypeFileName(IntPtr edit, string text)
    {
        // Typing raises the edit notifications used by Explorer's filename combo.
        Send(edit, 0x00B1, 0, new IntPtr(-1)); // EM_SETSEL
        foreach (char character in text)
            Send(edit, 0x0102, character, new IntPtr(1)); // WM_CHAR
    }

    public static string ReadText(IntPtr window)
    {
        IntPtr buffer = Marshal.AllocHGlobal(1024);
        try {
            int length = Send(window, 0x000D, 512, buffer).ToInt32(); // WM_GETTEXT
            return Marshal.PtrToStringUni(buffer, length);
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    private static IAccessible Accessible(IntPtr window)
    {
        Guid iid = typeof(IAccessible).GUID;
        IAccessible accessible;
        // OBJID_CLIENT
        Marshal.ThrowExceptionForHR(AccessibleObjectFromWindow(window, 0xFFFFFFFC, ref iid, out accessible));
        return accessible;
    }

    private static IEnumerable<object> Children(IAccessible parent)
    {
        var children = new object[parent.accChildCount];
        if (children.Length == 0) yield break;
        int fetched;
        Marshal.ThrowExceptionForHR(AccessibleChildren(parent, 0, children.Length, children, out fetched));
        for (int i = 0; i < fetched; i++) yield return children[i];
    }

    // Tree view items are simple MSAA children. Do not print their titles.
    public static int VisibleTreeRows(IntPtr window, string name)
    {
        var tree = Accessible(window);
        int matches = 0;
        foreach (object child in Children(tree)) {
            if (child is int && tree.get_accName(child).EndsWith(" - " + name, StringComparison.Ordinal) &&
                (Convert.ToInt32(tree.get_accState(child)) & 0x8000) == 0) matches++;
        }
        return matches;
    }

    private static object TreeRow(IAccessible tree, string name)
    {
        foreach (object child in Children(tree))
            if (child is int && tree.get_accName(child).EndsWith(" - " + name, StringComparison.Ordinal))
                return child;
        return null;
    }

    // Whether the tree holds the row, visible or not.
    public static bool HasTreeRow(IntPtr window, string name)
    {
        return TreeRow(Accessible(window), name) != null;
    }

    public static bool SelectTreeRow(IntPtr window, string name)
    {
        var tree = Accessible(window);
        object row = TreeRow(tree, name);
        if (row != null) tree.accSelect(3, row); // Take focus and selection.
        return row != null;
    }

    // Opens or closes a row the way a screen reader does, without selecting it.
    public static bool ToggleTreeRow(IntPtr window, string name)
    {
        var tree = Accessible(window);
        object row = TreeRow(tree, name);
        if (row != null) tree.accDoDefaultAction(row);
        return row != null;
    }

    public static bool IsTreeRowSelected(IntPtr window, string name)
    {
        var tree = Accessible(window);
        object row = TreeRow(tree, name);
        return row != null && (Convert.ToInt32(tree.get_accState(row)) & 0x2) != 0;
    }

    // Rows with something under them that are closed.
    public static int ClosedTreeRows(IntPtr window)
    {
        var tree = Accessible(window);
        int closed = 0;
        foreach (object child in Children(tree))
            if (child is int && (Convert.ToInt32(tree.get_accState(child)) & 0x400) != 0) closed++;
        return closed;
    }


    public static void ClickTab(IntPtr window, string label)
    {
        var tabs = Accessible(window);
        foreach (object child in Children(tabs)) {
            var tab = child as IAccessible ?? tabs;
            object id = child is IAccessible ? 0 : child;
            if (tab.get_accName(id) != label) continue;
            int x, y, width, height;
            tab.accLocation(out x, out y, out width, out height, id);
            var point = new Point { X = x + width / 2, Y = y + height / 2 };
            if (!ScreenToClient(window, ref point)) throw new Win32Exception();
            var lparam = new IntPtr((point.Y << 16) | (point.X & 0xffff));
            Post(window, 0x0201, 1, lparam); // WM_LBUTTONDOWN
            Post(window, 0x0202, 0, lparam); // WM_LBUTTONUP
            return;
        }
        throw new InvalidOperationException("Tab missing: " + label);
    }
}
