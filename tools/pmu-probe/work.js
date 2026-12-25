function objects(n) {
    var keep = [], sum = 0;
    for (var i = 0; i < n; i++) {
        var v = { id: i, name: "n" + i, tags: [i & 7, i % 13] };
        keep.push(v);
        if (keep.length > 5000) {
            keep = [];
        }
        sum = (sum + v.name.length + v.tags[1]) | 0;
    }
    return sum;
}

function strings(n) {
    var parts = [], text = "";
    for (var i = 0; i < n; i++) {
        parts.push(String.fromCharCode(97 + (i * 7) % 26));
        if (parts.length === 64) {
            text += parts.join("");
            parts = [];
        }
    }
    var hash = 0;
    for (var j = 0; j < text.length; j++) {
        hash = (hash * 31 + text.charCodeAt(j)) | 0;
    }
    return hash + text.match(/a[h-o]+v/g).length;
}

function maps(n) {
    var m = new Map(), sum = 0;
    for (var i = 0; i < n; i++) {
        m.set("k" + (i % 4096), i);
        sum = (sum + m.get("k" + ((i * 31) % 4096))) | 0;
    }
    return sum + m.size;
}

[objects(1500000), strings(2000000), maps(1500000)].join(":");
